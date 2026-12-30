//! Exercise the same bank and group paths used by the desktop.
use super::*;
use crate::{
    catalog::units::{Scope, Unit},
    chroma::fixture,
    simulation::with_control_links,
    studio::{Group, Kind, Layer, Output, Program, Timeline, layout::Selection},
};
use std::time::Instant;

const TARGET: Output = Output::Product(PID);

fn unit() -> Unit {
    Unit::new(PID, b"studio", 1)
}

fn scene(m: &Rc<RefCell<Mouse>>) -> Result<Group> {
    let panel = with_control_links(vec![link(m)], || {
        scenes::Panel::probe(PID, &Default::default())
    })?;
    assert!(
        scenes::candidate(PID) && scenes::ambient_candidate(PID) && !scenes::reset_candidate(PID)
    );
    assert_eq!(panel.lighting_map(), Some((0, true)));
    assert_eq!(panel.ambient_lights(), Some(2));
    assert_eq!(panel.labels().map(|(id, _)| id).collect::<Vec<_>>(), [1, 4]);
    let mut wheel = Layer::new(Kind::Static, 4000);
    wheel.target = Some(TARGET);
    wheel.pixels = Some(Selection {
        layout: 0,
        cells: [2].into(),
    });
    wheel.stops.insert(0, [200, 100, 20]);
    let mut logo = wheel.clone();
    logo.pixels.as_mut().unwrap().cells = [0x602].into();
    logo.stops.insert(0, [50, 140, 210]);
    let program = Program::Layers(Timeline {
        level: 50,
        layers: vec![wheel, logo],
        ..Default::default()
    });
    assert!(panel.supports(&program));
    assert!(m.borrow().writes.is_empty());
    Ok(Group {
        pid: PID,
        token: 1,
        slot: 0,
        targets: [(TARGET, program)].into(),
        panels: [(PID, panel)].into(),
        replacing: Default::default(),
        start: Instant::now(),
    })
}

fn start(bank: &mut scenes::Bank, m: &Rc<RefCell<Mouse>>, g: &Group) -> Result<()> {
    with_control_links(vec![link(m)], || {
        bank.start(g, &Default::default(), &[(PID, unit())].into())
    })
}

#[test]
fn selected_lights_survive_replacement_and_restore_the_pre_studio_pair() -> Result<()> {
    Scope::Device(unit()).run(|| {
        let m = mouse();
        m.borrow_mut().lost_ack = true;
        let original = m.borrow().effects.clone();
        let mut g = scene(&m)?;
        let mut bank = scenes::Bank::default();
        start(&mut bank, &m, &g)?;
        assert!(bank.animated());
        assert_eq!(bank.tokens().collect::<Vec<_>>(), [(TARGET, 1)]);
        assert_eq!(
            m.borrow().writes,
            [
                vec![0, 1, 1, 0, 0, 1, 100, 50, 10],
                vec![0, 4, 1, 0, 0, 1, 25, 70, 105]
            ]
        );
        assert_eq!(bank.probe(PID, &Default::default())?, g.panels[&PID]);
        let mut session = inspect(&m);
        bank.overlay(PID, &mut session, &mut vec![]);
        assert_eq!(edits(&session)[0].previous, Value::Effect(3, [0; 3]));
        g.token = 2;
        g.replacing.insert(TARGET, 1);
        let Program::Layers(t) = g.targets.get_mut(&TARGET).unwrap() else {
            unreachable!()
        };
        t.layers.remove(0);
        start(&mut bank, &m, &g)?;
        assert_eq!(m.borrow().writes.len(), 3);
        assert_eq!(m.borrow().effects[0], original[0]);
        assert_ne!(m.borrow().effects[1], original[1]);
        bank.stop(Some(1), None, None)?;
        assert_eq!(m.borrow().writes.len(), 3);
        bank.stop(Some(2), None, None)?;
        assert_eq!(m.borrow().writes.len(), 4);
        assert_eq!(m.borrow().effects, original);
        assert!(m.borrow().level_writes.is_empty());
        Ok(())
    })
}

#[test]
fn a_mouse_animation_keeps_a_deliberately_dark_wheel() -> Result<()> {
    use crate::{chroma::animation::Animation, studio::exchange::animation::Device};
    let mut colors = vec![[0; 3]; 9 * 7];
    colors[7 * 7 + 3] = [100, 80, 60];
    let clip = Animation::from_frames(
        crate::chroma::Kind::Mouse,
        9,
        7,
        [(std::time::Duration::from_secs(1), colors)],
    )?;
    let review = Device::new(PID, 0).unwrap().review("Dark wheel", &clip)?;
    let mut t = review.entries[0].data.clone().unwrap();
    t.level = 100;
    Scope::Device(unit()).run(|| {
        let m = mouse();
        let before = m.borrow().effects.clone();
        let mut g = scene(&m)?;
        g.targets.insert(TARGET, Program::Layers(t));
        let mut bank = scenes::Bank::default();
        start(&mut bank, &m, &g)?;
        assert_eq!(
            m.borrow().writes,
            [
                vec![0, 1, 1, 0, 0, 1, 0, 0, 0],
                vec![0, 4, 1, 0, 0, 1, 100, 80, 60]
            ]
        );
        let game = fixture(
            crate::chroma::Kind::Mouse,
            serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0xff}}),
        );
        assert!(bank.game(PID, &game, true, &Default::default()).is_err());
        bank.stop(None, None, None)?;
        assert_eq!(m.borrow().effects, before);
        Ok(())
    })
}

#[test]
fn ambient_projects_top_and_bottom_to_separate_samples_without_capture() -> Result<()> {
    use crate::studio::{
        ambient::{Grid, Rate, TILES},
        layout,
        quick::Area,
    };
    Scope::Device(unit()).run(|| {
        let m = mouse();
        let mut g = scene(&m)?;
        let targets = [(TARGET, (g.panels.remove(&PID).unwrap(), [0, 0]))].into();
        let mut programs = scenes::ambient_plan(&targets, Area([0, 0, 100, 100]), Rate::TWO, true)?;
        let Program::Layers(t) = programs.get_mut(&TARGET).unwrap() else {
            unreachable!()
        };
        let colors = Grid(std::array::from_fn(|i| {
            if i < TILES / 2 {
                [255, 0, 0]
            } else {
                [0, 0, 255]
            }
        }));
        t.layers[0].projection.as_mut().unwrap().apply(&colors);
        let map = layout::find(PID, 0).unwrap();
        for cell in map.visible() {
            let color = if cell.region == 1 {
                [255, 0, 0]
            } else {
                [0, 0, 255]
            };
            assert_eq!(t.pixel(0, cell.region, map, cell, 0.)?, color);
        }
        assert!(m.borrow().writes.is_empty());
        Ok(())
    })
}

#[test]
fn studio_keeps_ownership_through_a_game_and_a_verified_display_rule() -> Result<()> {
    Scope::Device(unit()).run(|| {
        let m = mouse();
        let original = m.borrow().effects.clone();
        let mut g = scene(&m)?;
        let Program::Layers(t) = g.targets.get_mut(&TARGET).unwrap() else {
            unreachable!()
        };
        t.layers.pop();
        let mut bank = scenes::Bank::default();
        start(&mut bank, &m, &g)?;
        assert_eq!(m.borrow().writes.len(), 1);
        let studio = m.borrow().effects.clone();
        let game = fixture(
            crate::chroma::Kind::Mouse,
            serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}}),
        );
        bank.game(PID, &game, true, &Default::default())?;
        bank.tick()?;
        assert_eq!(bank.game_owner(TARGET), Some(game.owner));
        bank.end_games(&Default::default())?;
        assert_eq!(m.borrow().effects, studio);
        assert_eq!(bank.tokens().collect::<Vec<_>>(), [(TARGET, 1)]);
        scenes::adaptive::exercise_elite_dimmer(link(&m), &mut bank)?;
        assert_eq!(m.borrow().level_writes.len(), 4);
        assert_eq!(m.borrow().live, [192, 128]);
        assert_eq!(m.borrow().levels, [85, 73]);
        bank.stop(None, None, None)?;
        assert_eq!(m.borrow().effects, original);
        Ok(())
    })
}

#[test]
fn stale_arrivals_mismatched_maps_dark_lights_and_foreign_edits_fail_closed() -> Result<()> {
    Scope::Device(unit()).run(|| {
        let m = mouse();
        let mut bank = scenes::Bank::default();
        let mut g = scene(&m)?;
        let program = &g.targets[&TARGET];
        let Program::Layers(t) = program else {
            unreachable!()
        };
        for kind in [Kind::Reactive, Kind::Battery] {
            let mut t = t.clone();
            t.layers[0].kind = kind;
            assert!(!g.panels[&PID].supports(&Program::Layers(t)));
        }
        let mut other = t.clone();
        other.layers[0].target = Some(Output::Product(0x0046));
        assert!(!g.panels[&PID].supports(&Program::Layers(other)));
        m.borrow_mut().live[1] = 0;
        assert!(start(&mut bank, &m, &g).is_err());
        m.borrow_mut().live[1] = 128;
        m.borrow_mut().masks[0] = vec![1, 1, 3];
        assert!(start(&mut bank, &m, &g).is_err());
        m.borrow_mut().masks[0] = vec![1, 1, 2, 3, 5, 8, 0];
        assert!(m.borrow().writes.is_empty());
        start(&mut bank, &m, &g)?;
        let n = m.borrow().writes.len();
        g.token = 2;
        g.replacing.insert(TARGET, 1);
        m.borrow_mut().effects[1][7] ^= 128;
        assert!(bank.probe(PID, &Default::default()).is_err());
        assert!(start(&mut bank, &m, &g).is_err());
        assert!(bank.stop(None, None, None).is_err());
        assert_eq!(m.borrow().writes.len(), n);
        assert!(m.borrow().level_writes.is_empty());
        Ok(())
    })
}

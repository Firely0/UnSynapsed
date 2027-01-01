use super::*;
use crate::{
    chroma::{
        Kind as Canvas, fixture,
        testing::{registration, send, with_server},
    },
    link::Transport,
    simulation::with_control_links,
    studio::{Layer, Timeline, layout::Selection},
};
use serde_json::json;
use std::{cell::RefCell, rc::Rc};

struct Strip {
    geometry: Vec<u8>,
    effects: Vec<u8>,
    level: u8,
    owner: u8,
    mode: Vec<u8>,
    writes: Vec<Vec<u8>>,
    fail_tail: bool,
    ignore: bool,
    lose: bool,
}
type Shared = Rc<RefCell<Strip>>;

fn strip() -> Shared {
    Rc::new(RefCell::new(Strip {
        geometry: vec![10, 25, 3, 1, 32],
        effects: vec![10, 0, 3, 8, 13],
        level: 181,
        owner: 1,
        mode: vec![0, 0, 3, 0, 2, 0],
        writes: Vec::new(),
        fail_tail: false,
        ignore: false,
        lose: false,
    }))
}

struct Mock(Shared, Option<[u8; 90]>);
impl Transport for Mock {
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        assert!(self.1.is_none());
        assert_eq!(b[..5], [0; 5]);
        assert_eq!(b[88], b[2..88].iter().fold(0, |a, b| a ^ b));
        let mut h = self.0.borrow_mut();
        let cmd = &b[5..8 + usize::from(b[5])];
        if b[7] < 128 {
            h.writes.push(cmd.to_vec());
        }
        let response = match cmd {
            [80, 15, 0x80, ..] => h.geometry.clone(),
            [80, 15, 0x81, 5 | 10 | 11, ..] => h.effects.clone(),
            [80, 15, 0x82, 0, 0, ..] => h.mode.clone(),
            [1, 15, 0x90, 0] => vec![h.owner],
            [3, 15, 0x84, 1, zone, 0] => vec![1, *zone, h.level],
            [6, 15, 2, 0, 0, 3 | 8, 0, _, 0] => {
                if !h.ignore {
                    h.mode = cmd[3..].to_vec();
                }
                if std::mem::take(&mut h.lose) {
                    bail!("Lost acknowledgement");
                }
                vec![]
            }
            [80, 15, 3, 0, 0, 0, 0, 24, ..] | [26, 15, 3, 0, 0, 0, 25, 31, ..] => {
                assert_eq!(h.mode, [0, 0, 8, 0, 0, 0]);
                if h.fail_tail && cmd[0] == 26 {
                    bail!("Lost tail")
                }
                return Ok(());
            }
            _ => panic!("Unexpected request {cmd:?}"),
        };
        let mut reply = [0; 90];
        reply[0] = 2;
        reply[5] = response.len() as u8;
        reply[6..8].copy_from_slice(&b[6..8]);
        reply[8..8 + response.len()].copy_from_slice(&response);
        reply[88] = reply[2..88].iter().fold(0, |a, b| a ^ b);
        self.1 = Some(reply);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        self.1.take().context("No reply expected")
    }
}
fn link(h: &Shared) -> Link {
    Link {
        pid: PID,
        io: Box::new(Mock(h.clone(), None)),
    }
}
fn unit() -> Unit {
    Unit::new(PID, b"strip", 1)
}
const TARGET: Output = Output::Product(PID);

fn group(h: &Shared) -> Result<Group> {
    let panel = with_control_links(vec![link(h)], || Panel::probe(PID, &radio::Routes::new()))?;
    assert_eq!(panel.lighting_map(), Some((0, true)));
    assert_eq!(panel.ambient_lights(), Some(32));
    let mut front = Layer::new(Kind::Static, 4000);
    front.target = Some(TARGET);
    front.pixels = Some(Selection {
        layout: 0,
        cells: [0, 9, 0x709, 0x700, 0x100].into(),
    });
    front.stops.insert(0, [255, 0, 0]);
    let mut base = Layer::new(Kind::Static, 4000);
    base.stops.insert(0, [0, 0, 255]);
    let program = Program::Layers(Timeline {
        level: 50,
        layers: vec![front, base],
        ..Default::default()
    });
    assert!(panel.supports(&program));
    Ok(Group {
        pid: PID,
        token: 1,
        slot: 0,
        targets: [(TARGET, program)].into(),
        panels: [(PID, panel)].into(),
        replacing: BTreeMap::new(),
        start: Instant::now(),
    })
}
fn start(bank: &mut Bank, h: &Shared, g: &Group) -> Result<()> {
    with_control_links(vec![link(h)], || {
        bank.start(g, &radio::Routes::new(), &[(PID, unit())].into())
    })
}

#[test]
fn kitsune_uses_clockwise_led_addresses_and_restores_once_across_studio_replacement() -> Result<()>
{
    let h = strip();
    h.borrow_mut().mode.resize(80, 0);
    let mut g = group(&h)?;
    let pref = crate::product::Preference::Choice("Spectrum Cycling".into());
    let panel = &g.panels[&PID];
    assert!(
        panel
            .quick_frame(|key| (key == "Quick Effect").then_some(&pref))
            .is_some()
    );
    assert!(
        panel
            .quick_frame(|key| match key {
                "Enabled" => Some(&crate::product::Preference::Toggle(false)),
                "Quick Effect" => Some(&pref),
                _ => None,
            })
            .is_none()
    );
    assert!(h.borrow().writes.is_empty());
    let mut bank = Bank::default();
    h.borrow_mut().lose = true;
    start(&mut bank, &h, &g)?;
    bank.tick()?;
    let writes = std::mem::take(&mut h.borrow_mut().writes);
    assert_eq!(writes.len(), 3);
    assert_eq!(writes[0], [6, 15, 2, 0, 0, 8, 0, 0, 0]);
    assert_eq!(writes[1][..8], [80, 15, 3, 0, 0, 0, 0, 24]);
    assert_eq!(writes[2][..8], [26, 15, 3, 0, 0, 0, 25, 31]);
    let row = [&writes[1][8..], &writes[2][8..]].concat();
    assert_eq!(row.len(), 96);
    for (i, rgb) in row.chunks_exact(3).enumerate() {
        assert_eq!(
            rgb,
            if [0, 9, 16, 25, 31].contains(&i) {
                [128, 0, 0]
            } else {
                [0, 0, 128]
            }
        );
    }
    g.token = 2;
    g.replacing.insert(TARGET, 1);
    start(&mut bank, &h, &g)?;
    assert_eq!(std::mem::take(&mut h.borrow_mut().writes), writes[1..]);
    h.borrow_mut().level = 35;
    h.borrow_mut().lose = true;
    bank.stop(None, None, None)?;
    assert_eq!(h.borrow().writes, [vec![6, 15, 2, 0, 0, 3, 0, 2, 0]]);
    assert_eq!(h.borrow().level, 35);
    Ok(())
}

#[test]
fn kitsune_desktop_rules_scale_both_halves_without_touching_saved_brightness() -> Result<()> {
    let h = strip();
    let mut bank = Bank::default();
    start(&mut bank, &h, &group(&h)?)?;
    let before = std::mem::take(&mut h.borrow_mut().writes);
    adaptive::exercise_playback(unit(), &mut bank)?;
    let writes = std::mem::take(&mut h.borrow_mut().writes);
    assert_eq!(writes.len(), 4);
    for i in 0..2 {
        assert_eq!(writes[i][..8], before[i + 1][..8]);
        assert!(writes[i][8..].iter().all(|&b| b == 0));
        assert_eq!(writes[i + 2], before[i + 1]);
    }
    bank.stop(None, None, None)?;
    assert_eq!(h.borrow().level, 181);
    Ok(())
}

#[test]
fn kitsune_game_link_frames_restore_the_arrival_and_yield_to_a_different_owner() {
    assert!(candidate(PID) && game_candidate(PID) && ambient_candidate(PID));
    assert!(!reset_candidate(PID));
    for wrong in [0x1012, 0x1025, 0x0a4c] {
        assert!(!candidate(wrong) && !game_candidate(wrong) && !ambient_candidate(wrong));
    }
    let h = strip();
    let routes = radio::Routes::new();
    with_server(|feed, port| {
        let registration = send(
            port,
            "POST",
            "/razer/chromasdk",
            &registration("Arcade", "game"),
        );
        let client = registration["sessionid"].as_u64().unwrap() as u16;
        let paint = json!({"effect":"CHROMA_STATIC", "param":{"color":0x452301}});
        assert_eq!(
            send(client, "PUT", "/chromasdk/chromalink", &paint)["result"],
            0
        );
        let snapshot = feed.snapshot();
        let frame = snapshot.get(Canvas::Link).unwrap();
        let mut bank = Bank::default();
        with_control_links(vec![], || {
            assert!(bank.game(PID, frame, true, &routes).is_err())
        });
        Scope::Device(unit()).run(|| {
            for rate in [0, 1, 2] {
                h.borrow_mut().mode[4] = rate;
                with_control_links(vec![link(&h), link(&h)], || {
                    bank.game(PID, frame, true, &routes)
                })
                .unwrap();
                assert!(h.borrow().writes.is_empty());
                bank.tick().unwrap();
                assert_eq!(bank.game_owner(TARGET), Some(frame.owner));
                let writes = std::mem::take(&mut h.borrow_mut().writes);
                assert_eq!(writes[1][8..], [1, 35, 69].repeat(25));
                assert_eq!(writes[2][8..], [1, 35, 69].repeat(7));
                if rate < 2 {
                    bank.end_games(&Default::default()).unwrap();
                    assert_eq!(
                        std::mem::take(&mut h.borrow_mut().writes),
                        [vec![6, 15, 2, 0, 0, 3, 0, rate, 0]]
                    );
                } else {
                    h.borrow_mut().owner = 0;
                    bank.game(
                        PID,
                        &fixture(Canvas::Link, json!({"effect":"CHROMA_NONE"})),
                        false,
                        &routes,
                    )
                    .unwrap();
                    assert!(bank.tick().is_err());
                    assert!(h.borrow().writes.is_empty());
                }
            }
        });
    });
}

#[test]
fn kitsune_refuses_ambiguous_strips_unrestorable_effects_and_unclaimed_lights() -> Result<()> {
    for bad in 0..13 {
        let h = strip();
        let mut s = h.borrow_mut();
        match bad {
            0 => s.geometry = vec![10, 25, 3, 1, 32, 5, 25, 3, 1, 32],
            1 => s.geometry[4] = 31,
            2 => s.geometry[2] = 4,
            3 => s.effects[0] = 5,
            4 => {
                s.effects.remove(2);
            }
            5 => {
                s.effects.remove(3);
            }
            6 => s.level = 0,
            7 => s.mode[0] = 1,
            8 => s.mode[2] = 13,
            9 => s.mode = vec![0, 0, 8, 0, 0, 0],
            10 => s.mode[4] = 3,
            11 => s.mode.push(1),
            _ => s.owner = 0,
        }
        drop(s);
        assert!(group(&h).is_err(), "accepted {bad}");
        assert!(h.borrow().writes.is_empty());
    }
    let h = strip();
    let g = group(&h)?;
    let mut bank = Bank::default();
    h.borrow_mut().owner = 0;
    assert!(start(&mut bank, &h, &g).is_err());
    assert!(h.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn refused_strip_selector_never_starts_a_row_or_resets_the_strip() -> Result<()> {
    let h = strip();
    let g = group(&h)?;
    let mut bank = Bank::default();
    let result = with_control_links(vec![matching_refusal(link(&h), [15, 2])], || {
        bank.start(&g, &radio::Routes::new(), &[(PID, unit())].into())
    });
    assert!(result.is_err());
    assert_eq!(h.borrow().writes.len(), 1);
    Ok(())
}

#[test]
fn kitsune_checks_activation_before_the_first_range_and_recovers_a_broken_tail() -> Result<()> {
    for ignored in [true, false] {
        let h = strip();
        let g = group(&h)?;
        h.borrow_mut().ignore = ignored;
        h.borrow_mut().fail_tail = true;
        assert!(start(&mut Bank::default(), &h, &g).is_err());
        assert_eq!(h.borrow().writes.len(), if ignored { 1 } else { 4 });
        assert_eq!(h.borrow().mode, [0, 0, 3, 0, 2, 0]);
    }
    for changed in [0, 1, 2] {
        let h = strip();
        let g = group(&h)?;
        let mut bank = Bank::default();
        let _guard = install_device_lighting(DeviceLighting::default());
        device_lighting_routes([(PID, unit())].into());
        start(&mut bank, &h, &g)?;
        h.borrow_mut().writes.clear();
        match changed {
            0 => h.borrow_mut().mode = vec![0, 0, 3, 0, 1, 0],
            1 => h.borrow_mut().geometry[4] = 31,
            _ => device_lighting_routes([(PID, Unit::new(PID, b"strip", 2))].into()),
        }
        assert!(bank.stop(None, None, None).is_err());
        assert!(h.borrow().writes.is_empty());
    }
    Ok(())
}

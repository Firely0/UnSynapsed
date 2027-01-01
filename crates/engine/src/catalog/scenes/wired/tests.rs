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

const MODE: [u8; 5] = [2, 0, 4, 3, 0];
const NORMAL: [u8; 5] = [2, 0, 4, 0, 0];
const NATIVE: [u8; 9] = [6, 15, 2, 0, 0, 3, 0, 0, 0];
const CUSTOM: [u8; 9] = [6, 15, 2, 0, 0, 8, 0, 0, 0];
const PIDS: [u16; 3] = [0x059f, 0x05b6, 0x05b9];

#[derive(Default)]
struct Device {
    pid: u16,
    region: Vec<u8>,
    effects: Vec<u8>,
    selector: Vec<u8>,
    mode: [u8; 2],
    level: u8,
    owner: u8,
    power: Vec<u8>,
    writes: Vec<Vec<u8>>,
    lost: usize,
    ignore: usize,
    interrupted: usize,
    replace: usize,
}

#[derive(Clone)]
struct Mock(Rc<RefCell<Device>>);
impl Mock {
    fn new(pid: u16) -> Self {
        let id = if matches!(pid, 0x059f | MAKO_X) { 0 } else { 4 };
        let cols = if pid == MAKO_X { 10 } else { 1 };
        Self(Rc::new(RefCell::new(Device {
            pid,
            region: vec![id, 20, 3, 1, cols],
            effects: vec![id, 0, 1, 2, 3, 8],
            selector: NATIVE[3..].to_vec(),
            level: 187,
            owner: 1,
            power: vec![1, 2],
            ..Device::default()
        })))
    }
    fn pid(&self) -> u16 {
        self.0.borrow().pid
    }
    fn unit(&self) -> Unit {
        Unit::new(self.pid(), b"wired", 1)
    }
    fn link(&self) -> Link {
        Link {
            pid: self.pid(),
            io: Box::new(Endpoint(self.clone(), None)),
        }
    }
    fn take(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.0.borrow_mut().writes)
    }
    fn probe(&self) -> Result<Panel> {
        with_control_links(vec![self.link()], || {
            Panel::probe(self.pid(), &radio::Routes::new())
        })
    }
    fn group(&self) -> Result<Group> {
        let panel = self.probe()?;
        assert_eq!(panel.lighting_map(), Some((0, true)));
        let mako = self.pid() == MAKO_X;
        assert_eq!(panel.ambient_lights(), Some(if mako { 10 } else { 1 }));
        let pid = self.pid();
        let target = Output::Product(pid);
        let mut layer = Layer::new(Kind::Static, 4000);
        layer.target = Some(target);
        layer.pixels = Some(Selection {
            layout: 0,
            cells: [if mako { 0x401 } else { 0 }].into(),
        });
        layer.stops.insert(0, [255, 20, 0]);
        let program = Program::Layers(Timeline {
            level: 50,
            layers: vec![layer],
            ..Default::default()
        });
        assert!(panel.supports(&program));
        Ok(Group {
            pid,
            token: 1,
            slot: 0,
            targets: [(target, program)].into(),
            panels: [(pid, panel)].into(),
            replacing: BTreeMap::new(),
            start: Instant::now(),
        })
    }
    fn start(&self, bank: &mut Bank, g: &Group) -> Result<()> {
        with_control_links(vec![self.link()], || {
            bank.start(
                g,
                &radio::Routes::new(),
                &[(self.pid(), self.unit())].into(),
            )
        })
    }
}

struct Endpoint(Mock, Option<[u8; 90]>);
impl Transport for Endpoint {
    fn send(&mut self, p: &[u8; 90]) -> Result<()> {
        assert!(self.1.is_none());
        let mut h = self.0.0.borrow_mut();
        let cmd = &p[5..8 + usize::from(p[5])];
        if p[7] < 128 {
            assert!(allowed(h.pid, p));
            h.writes.push(cmd.to_vec());
            if h.interrupted == h.writes.len() {
                bail!("Interrupted")
            }
            if h.ignore != h.writes.len() {
                match cmd {
                    [2, 0, 4, m @ (0 | DRIVER), 0] => {
                        assert_eq!(h.selector, NATIVE[3..]);
                        h.mode = [*m, 0];
                    }
                    [6, 15, 2, 0, 0, 3 | 8, 0, 0, 0] => {
                        assert_eq!(h.mode, [DRIVER, 0]);
                        h.selector = cmd[3..].to_vec();
                    }
                    [8, 15, 3, 0, 0, 0, 0, 0, _, _, _] | [35, 15, 3, 0, 0, 0, 0, 9, ..] => {
                        assert_eq!(h.mode, [DRIVER, 0]);
                        assert_eq!(h.selector, CUSTOM[3..]);
                        return Ok(());
                    }
                    _ => panic!("Unexpected headset write {cmd:?}"),
                }
            }
            if h.replace == h.writes.len() {
                h.owner = 0;
            }
            if h.lost == h.writes.len() {
                bail!("Lost acknowledgement")
            }
        }
        let data = match cmd {
            [80, 15, 0x80, ..] => h.region.clone(),
            [80, 15, 0x81, id, ..] if *id == h.region[0] => h.effects.clone(),
            [80, 15, 0x82, 0, 0, ..] => h.selector.clone(),
            [2, 0, 0x84, 0, 0] => h.mode.to_vec(),
            [1, 15, 0x90, 0] if matches!(h.pid, 0x059f | 0x05b6) => vec![h.owner],
            [0, 7, 0x9a] if h.pid == MAKO_X => h.power.clone(),
            [3, 15, 0x84, 1, 0, 0] => vec![1, 0, h.level],
            _ if p[7] < 128 => vec![],
            _ => panic!("Unexpected headset query {cmd:?}"),
        };
        let mut reply = [0; 90];
        reply[..2].copy_from_slice(&[2, TX]);
        reply[5] = data.len() as u8;
        reply[6..8].copy_from_slice(&p[6..8]);
        reply[8..8 + data.len()].copy_from_slice(&data);
        reply[88] = reply[2..88].iter().fold(0, |a, b| a ^ b);
        self.1 = Some(reply);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        self.1.take().context("Unexpected headset reply")
    }
}

#[test]
fn display_and_idle_scale_only_the_reviewed_scene_on_the_same_usb_arrival() -> Result<()> {
    for pid in PIDS.into_iter().chain([MAKO_X]) {
        let h = Mock::new(pid);
        let mut bank = Bank::default();
        h.start(&mut bank, &h.group()?)?;
        let before = h.take().pop().unwrap();
        adaptive::exercise_playback(h.unit(), &mut bank)?;
        let mut dark = before.clone();
        dark[8..].fill(0);
        assert_eq!(h.take(), [dark, before]);
        bank.stop(None, None, None)?;
        assert_eq!(h.take(), [NATIVE.to_vec(), NORMAL.to_vec()]);
        assert_eq!(h.0.borrow().level, 187);
    }
    Ok(())
}

#[test]
fn mako_x_orders_the_ring_by_wire_address_and_releases_after_power_loss() -> Result<()> {
    let h = Mock::new(MAKO_X);
    assert_eq!(h.probe()?.labels().collect::<Vec<_>>(), [(0, "Speaker")]);
    let map = crate::studio::layout::find(MAKO_X, 0).unwrap();
    for (index, id) in [0x502, 0x503, 0x404, 0x205, 0x104, 3, 2, 0x101, 0x200, 0x401]
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            map.visible().find(|c| c.id == id).unwrap().leds,
            [index as u16]
        );
    }
    let g = h.group()?;
    let mut bank = Bank::default();
    h.start(&mut bank, &g)?;
    let mut expected = vec![35, 15, 3, 0, 0, 0, 0, 9];
    expected.extend([0; 27]);
    expected.extend([128, 10, 0]);
    assert_eq!(h.take(), [MODE.to_vec(), CUSTOM.to_vec(), expected]);
    h.0.borrow_mut().power = vec![2, 3];
    assert!(read(&mut h.link()).is_err());
    bank.stop(None, None, None)?;
    assert_eq!(h.take(), [NATIVE.to_vec(), NORMAL.to_vec()]);
    assert_eq!(h.0.borrow().level, 187);
    assert!(candidate(MAKO_X) && game_candidate(MAKO_X) && ambient_candidate(MAKO_X));
    assert!(!reset_candidate(MAKO_X) && !adaptive::candidate(MAKO_X));
    assert!(!candidate(0x05ab));
    Ok(())
}

#[test]
fn mako_x_needs_a_matching_rgb_map_a_pc_and_normal_power() {
    let h = Mock::new(MAKO_X);
    for pc in 0..=3 {
        for pd in 0..=10 {
            h.0.borrow_mut().power = vec![pc, pd];
            assert_eq!(
                h.probe().is_ok(),
                matches!(pc, 1 | 2) && matches!(pd, 1 | 2)
            );
        }
    }
    for bad in [vec![], vec![1], vec![2, 1, 0]] {
        h.0.borrow_mut().power = bad;
        assert!(h.probe().is_err());
    }
    h.0.borrow_mut().power = vec![2, 1];
    for bad in [
        [0, 20, 3, 1, 12],
        [0, 20, 3, 1, 1],
        [4, 20, 3, 1, 10],
        [0, 20, 1, 1, 10],
    ] {
        h.0.borrow_mut().region = bad.to_vec();
        assert!(h.probe().is_err());
    }
    assert!(h.take().is_empty());
}

#[test]
fn a_verified_single_cell_transfers_the_original_receipt_to_its_replacement() -> Result<()> {
    for pid in PIDS {
        let output = Output::Product(pid);
        let h = Mock::new(pid);
        let mut g = h.group()?;
        assert!(h.take().is_empty());
        let mut bank = Bank::default();
        h.start(&mut bank, &g)?;
        bank.tick()?;
        let row = vec![8, 15, 3, 0, 0, 0, 0, 0, 128, 10, 0];
        assert_eq!(h.take(), [MODE.to_vec(), CUSTOM.to_vec(), row.clone()]);
        g.token = 2;
        g.replacing.insert(output, 1);
        h.start(&mut bank, &g)?;
        assert_eq!(h.take(), [row]);
        bank.stop(None, None, None)?;
        assert_eq!(h.take(), [NATIVE.to_vec(), NORMAL.to_vec()]);
        assert_eq!(h.0.borrow().level, 187);
        assert!(candidate(pid) && game_candidate(pid) && ambient_candidate(pid));
        assert!(!reset_candidate(pid) && !adaptive::candidate(pid));
    }
    Ok(())
}

#[test]
fn reject_an_unlit_ambiguous_foreign_or_non_reversible_audio_route_before_writing() {
    for bad in 0..14 {
        let h = Mock::new(0x05b6);
        {
            let mut state = h.0.borrow_mut();
            match bad {
                0 => state.region.clear(),
                1 => state.region.push(1),
                2 => state.region[0] = 0,
                3 => state.region[2] = 1,
                4 => state.region[4] = 2,
                5 => state.effects.retain(|&id| id != 8),
                6 => state.effects.retain(|&id| id != 3),
                7 => state.mode = [DRIVER, 0],
                8 => state.mode = [0, 1],
                9 => state.owner = 0,
                10 => state.level = 0,
                11 => state.selector = CUSTOM[3..].to_vec(),
                12 => state.selector[0] = 2,
                _ => state.selector[4] = 1,
            }
        }
        assert!(h.probe().is_err(), "case {bad}");
        assert!(h.take().is_empty());
    }
}

#[test]
fn refused_audio_setup_never_takes_over_a_matching_mode_or_selector() -> Result<()> {
    for (cmd, writes) in [([0, 4], 1), ([15, 2], 2)] {
        let h = Mock::new(0x059f);
        let g = h.group()?;
        let mut bank = Bank::default();
        let result = with_control_links(vec![matching_refusal(h.link(), cmd)], || {
            bank.start(&g, &radio::Routes::new(), &[(h.pid(), h.unit())].into())
        });
        assert!(result.is_err());
        assert_eq!(h.take().len(), writes);
    }
    Ok(())
}

#[test]
fn partial_activation_and_lost_acknowledgements_never_repeat_the_same_write() -> Result<()> {
    for failure in 1..=3 {
        let h = Mock::new(0x059f);
        let g = h.group()?;
        let mut bank = Bank::default();
        h.0.borrow_mut().interrupted = failure;
        assert!(h.start(&mut bank, &g).is_err());
        let expected = match failure {
            1 => vec![MODE.to_vec()],
            2 => vec![MODE.to_vec(), CUSTOM.to_vec(), NORMAL.to_vec()],
            _ => vec![
                MODE.to_vec(),
                CUSTOM.to_vec(),
                vec![8, 15, 3, 0, 0, 0, 0, 0, 128, 10, 0],
                NATIVE.to_vec(),
                NORMAL.to_vec(),
            ],
        };
        assert_eq!(h.take(), expected);
        assert_eq!(h.0.borrow().mode, [0; 2]);
        assert_eq!(h.0.borrow().selector, NATIVE[3..]);
    }
    for lost in [1, 2, 4, 5] {
        let h = Mock::new(0x05b9);
        let g = h.group()?;
        h.0.borrow_mut().lost = lost;
        let mut bank = Bank::default();
        h.start(&mut bank, &g)?;
        bank.stop(None, None, None)?;
        assert_eq!(h.take().len(), 5);
        assert_eq!(h.0.borrow().mode, [0; 2]);
    }
    for replace in [1, 2] {
        let h = Mock::new(0x05b6);
        let g = h.group()?;
        h.0.borrow_mut().replace = replace;
        assert!(h.start(&mut Bank::default(), &g).is_err());
        assert_eq!(h.take().len(), replace);
    }
    Ok(())
}

#[test]
fn headset_canvas_reaches_only_the_exact_wired_unit_and_yields_to_an_external_owner() {
    with_server(|feed, port| {
        let registration = send(
            port,
            "POST",
            "/razer/chromasdk",
            &registration("Wired", "game"),
        );
        let client = registration["sessionid"].as_u64().unwrap() as u16;
        let paint = json!({"effect":"CHROMA_STATIC", "param":{"color":0x452301}});
        assert_eq!(
            send(client, "PUT", "/chromasdk/headset", &paint)["result"],
            0
        );
        let snapshot = feed.snapshot();
        let frame = snapshot.get(Canvas::Headset).unwrap();
        for pid in PIDS {
            let h = Mock::new(pid);
            let routes = radio::Routes::new();
            let mut bank = Bank::default();
            with_control_links(vec![], || {
                assert!(bank.game(pid, frame, true, &routes).is_err())
            });
            Scope::Device(h.unit()).run(|| {
                with_control_links(vec![h.link(), h.link()], || {
                    bank.game(pid, frame, true, &routes)
                })
                .unwrap();
                assert!(h.take().is_empty());
                bank.tick().unwrap();
                let writes = h.take();
                assert_eq!(writes[2], [8, 15, 3, 0, 0, 0, 0, 0, 1, 35, 69]);
                if pid == 0x05b9 {
                    bank.end_games(&Default::default()).unwrap();
                    assert_eq!(h.take(), [NATIVE.to_vec(), NORMAL.to_vec()]);
                } else {
                    h.0.borrow_mut().owner = 0;
                    let black = fixture(Canvas::Headset, json!({"effect":"CHROMA_NONE"}));
                    bank.game(pid, &black, false, &routes).unwrap();
                    assert!(bank.tick().is_err());
                    assert!(h.take().is_empty());
                }
            });
        }
    });
}

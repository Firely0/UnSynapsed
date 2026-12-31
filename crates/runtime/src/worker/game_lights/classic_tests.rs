use super::*;
use crate::{
    chroma::{
        Inventory, model_guid,
        testing::{registration, send, with_server},
    },
    link::{Link, Transport},
    simulation::with_control_links,
};
use serde_json::{Value, json};
use std::{cell::RefCell, rc::Rc};

type Rgb = [u8; 3];

#[derive(Default)]
struct Device {
    colors: BTreeMap<u8, Rgb>,
    fault: Option<(u8, usize, u8)>,
    lose_reply: Option<u8>,
    written: Vec<(u8, Rgb)>,
    reads: usize,
}
struct Usb(Rc<RefCell<Device>>, [u8; 90]);

impl Transport for Usb {
    fn send(&mut self, p: &[u8; 90]) -> Result<()> {
        let mut d = self.0.borrow_mut();
        assert_eq!((p[1], p[6], p[8]), (0x1f, 3, 0));
        let op = p[7];
        let zone = p[9];
        let mut rgb = d.colors[&zone];
        if op >= 128 {
            d.reads += 1;
        }
        self.1 = *p;
        self.1[0] = 2;
        match (p[5], op) {
            (3, 0x80) => self.1[10] = 1,
            (3, 0x82) => self.1[10] = 0,
            (3, 0x83) => self.1[10] = 96,
            (5, 0x81) => self.1[10..13].copy_from_slice(&rgb),
            (5, 1) => {
                rgb.copy_from_slice(&p[10..13]);
                d.colors.insert(zone, rgb);
                d.written.push((zone, rgb));
                if d.lose_reply == Some(zone) {
                    d.lose_reply = None;
                    anyhow::bail!("lost acknowledgement");
                }
            }
            _ => panic!("unexpected command for legacy LEDs"),
        }
        if let Some((bad, byte, wrong)) = d.fault
            && op == bad
        {
            self.1[byte] = wrong;
        }
        self.1[88] = self.1[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.1)
    }
}

fn setup(pid: u16, zones: &[u8]) -> (Session, Unit, Rc<RefCell<Device>>) {
    let mut session = Session::default();
    let unit = Unit::new(pid, b"older LED device", 1);
    session.usb.push(pid);
    session.arrivals.insert(pid, unit);
    let device = Device {
        colors: zones.iter().map(|&z| (z, [z, 18, 24])).collect(),
        ..Device::default()
    };
    (session, unit, Rc::new(RefCell::new(device)))
}
fn link(pid: u16, d: &Rc<RefCell<Device>>) -> Link {
    Link {
        pid,
        io: Box::new(Usb(d.clone(), [0; 90])),
    }
}

fn client(feed: &Feed, port: u16, pid: u16) -> (u16, String) {
    let session = send(
        port,
        "POST",
        "/razer/chromasdk",
        &registration("Static light", "game"),
    );
    let port = session["sessionid"].as_u64().unwrap() as u16;
    let path = format!(
        "/chromasdk/devid={}",
        model_guid(PRODUCTS[&pid].model).unwrap()
    );
    let mut inventory = Inventory::default();
    inventory.add(&PRODUCTS[&pid]);
    feed.configure(inventory, &Default::default());
    assert_eq!(send(port, "GET", &path, &Value::Null)["connected"], 0);
    (port, path)
}

#[test]
fn classic_arrival_requires_a_stable_read_before_model_frames_and_restores_each_led() {
    for (pid, zones) in [(0x43, &[1, 4][..]), (0x3e, &[1, 5]), (0x208, &[5])] {
        with_server(|feed, port| {
            let (port, path) = client(feed, port, pid);
            let (mut s, unit, d) = setup(pid, zones);
            let before = d.borrow().colors.clone();
            let blocked = AtomicBool::new(false);
            with_control_links(vec![link(pid, &d), link(pid, &d)], || {
                s.game_lights(feed, &blocked).unwrap();
                s.game_lights(feed, &blocked).unwrap();
                assert_eq!(d.borrow().reads, zones.len() * 8);
                assert!(d.borrow().written.is_empty());
                let mut inventory = Inventory::default();
                inventory.add_classic(s.games.classic[&unit]);
                feed.configure(inventory, &Default::default());
                assert_eq!(send(port, "GET", &path, &Value::Null)["connected"], 1);
                let paint = json!({"effect":"CHROMA_STATIC","param":0x332211});
                assert_eq!(send(port, "PUT", &path, &paint)["result"], 0);
                s.game_lights(feed, &blocked).unwrap();
                s.panels.tick().unwrap();
                assert_eq!(
                    d.borrow().written,
                    zones.iter().map(|&z| (z, [17, 34, 51])).collect::<Vec<_>>()
                );
                assert_eq!(
                    send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
                    0
                );
                s.game_lights(feed, &blocked).unwrap();
                assert_eq!(d.borrow().colors, before);
                assert_eq!(d.borrow().written.len(), 2 * zones.len());
                s.arrivals.insert(pid, Unit::new(pid, b"another", 2));
                s.usb.clear();
                s.game_lights(feed, &blocked).unwrap();
                assert!(s.games.classic.is_empty());
            });
        });
    }
}

#[test]
fn classic_reports_reject_storage_aliases_misaddressed_off_or_animated_zones_without_writes() {
    let pid = 0x43;
    with_server(|feed, port| {
        let (port, path) = client(feed, port, pid);
        let paint = json!({"effect":"CHROMA_STATIC","param":0x332211});
        assert_eq!(send(port, "PUT", &path, &paint)["result"], 0);
        for failure in [
            (0x80, 10, 0),
            (0x81, 8, 1),
            (0x82, 10, 4),
            (0x83, 10, 0),
            (0x81, 9, 1),
        ] {
            let (mut s, _, d) = setup(pid, &[1, 4]);
            d.borrow_mut().fault = Some(failure);
            with_control_links(vec![link(pid, &d)], || {
                for _ in 0..2 {
                    s.game_lights(feed, &AtomicBool::new(false)).unwrap();
                    assert!(s.games.classic.is_empty());
                    assert!(!s.games.active());
                }
            });
            assert!(d.borrow().written.is_empty());
        }
        for pid in [0x3f, 0x48, 0x2080, 0x5c] {
            assert!(!classic::candidate(pid));
        }
    });
}

#[test]
fn failed_classic_frames_recover_owned_leds_and_never_undo_an_external_color() {
    let pid = 0x43;
    for lose in [true, false] {
        with_server(|feed, port| {
            let (port, path) = client(feed, port, pid);
            let (mut s, _, d) = setup(pid, &[1, 4]);
            let before = d.borrow().colors.clone();
            let blocked = AtomicBool::new(false);
            let paint = json!({"effect":"CHROMA_STATIC","param":0x332211});
            assert_eq!(send(port, "PUT", &path, &paint)["result"], 0);
            with_control_links(vec![link(pid, &d), link(pid, &d)], || {
                s.game_lights(feed, &blocked).unwrap();
                if lose {
                    d.borrow_mut().lose_reply = Some(4);
                    assert!(s.panels.tick().is_err());
                    s.games.interrupted(&s.live, &s.panels);
                    assert_eq!(d.borrow().colors, before);
                } else {
                    s.panels.tick().unwrap();
                    d.borrow_mut().colors.insert(1, [5, 22, 33]);
                    assert_eq!(
                        send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
                        0
                    );
                    assert!(s.game_lights(feed, &blocked).is_err());
                    assert_eq!(d.borrow().colors[&1], [5, 22, 33]);
                    assert_eq!(d.borrow().colors[&4], before[&4]);
                }
                assert!(s.games.classic.is_empty());
                let reads = d.borrow().reads;
                s.game_lights(feed, &blocked).unwrap();
                assert_eq!(d.borrow().reads, reads);
                assert!(s.games.classic.is_empty());
            });
        });
    }
}

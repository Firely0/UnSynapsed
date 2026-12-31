//! Two radio slots, one dedicated worker and a local game. No USB opens.
use super::*;
use crate::catalog::units::Unit;
use crate::chroma::testing::{registration, send, with_server};
use crate::model::{DOCK, DOCK_ZONE, Slot};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const BOTH: [u8; 7] = [2, 1, 0, 0xe8, 1, 2, 0x5c];
const ASLEEP: [u8; 7] = [2, 0, 0, 0xe8, 1, 2, 0x5c];

struct Dock {
    worker: Session,
    slots: Rc<Cell<[u8; 7]>>,
    profile: Rc<RefCell<Slot>>,
    writes: Rc<Cell<usize>>,
}

impl Dock {
    fn new() -> Self {
        let unit = Unit::new(DOCK, b"shared", 1);
        let slots = Rc::new(Cell::new(BOTH));
        let key = Slot {
            id: 2,
            label: "Blue".into(),
            identity: Some([42; 16]),
        };
        let profile = Rc::new(RefCell::new(key.clone()));
        let writes = Rc::new(Cell::new(0));
        let mut link = crate::simulation::game_dock({
            let slots = slots.clone();
            let profile = profile.clone();
            let writes = writes.clone();
            move |d| {
                if slots.get() == ASLEEP {
                    assert_eq!([d[6], d[7]], [0, 0xbf], "only the receiver may be queried");
                }
                if d[7] < 128 {
                    assert_eq!((d[6], d[8]), (15, 0));
                    writes.set(writes.get() + 1);
                }
                (slots.get(), profile.borrow().clone())
            }
        })
        .unwrap();
        let pairing = crate::pairing::Inventory::read(&mut link).unwrap();
        let mut worker = Session {
            usb: vec![DOCK],
            arrivals: [(DOCK, unit)].into(),
            observed_slot: Some(key.id),
            observed_key: Some(key),
            shared_dock: true,
            receiver_slots: [(DOCK, pairing)].into(),
            radios: [(0x025c, DOCK)].into(),
            link: Some(link),
            ..Default::default()
        };
        worker.reconcile_device_lighting();
        Self {
            worker,
            slots,
            profile,
            writes,
        }
    }
    fn send_to_worker(&mut self, feed: &Feed) {
        crate::simulation::with_control_links(vec![], || {
            self.worker
                .game_lights(feed, &AtomicBool::new(false))
                .unwrap();
        });
    }
    fn tick(&mut self) -> Result<()> {
        let s = &mut self.worker;
        let result = s.live.tick(s.link.as_mut().unwrap(), None, &s.lighting);
        if result.is_err() {
            s.games.interrupted(&s.live, &s.panels);
        }
        result.map(|_| ())
    }
    fn colors(&mut self) -> [[u8; 3]; 2] {
        [route(DOCK).model.zones[0].0, DOCK_ZONE].map(|id| {
            self.worker
                .link
                .as_mut()
                .unwrap()
                .read_light_raw(id, 0)
                .unwrap()
                .0
                .rgb
        })
    }
}

fn paint(port: u16, color: u32) {
    for kind in ["mouse", "chromalink"] {
        let data = json!({"effect":"CHROMA_STATIC","param":{"color":color}});
        assert_eq!(
            send(port, "PUT", &format!("/chromasdk/{kind}"), &data)["result"],
            0
        );
    }
}

fn game(run: impl FnOnce(&Feed, u16)) {
    let _policy = scenes::install_device_lighting(Default::default());
    with_server(|feed, discovery| {
        let id = send(
            discovery,
            "POST",
            "/razer/chromasdk",
            &registration("Arena", "game"),
        );
        let port = id["sessionid"].as_u64().unwrap() as u16;
        paint(port, 0xff);
        run(feed, port);
        assert_eq!(
            send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
            0
        );
    });
}

#[test]
fn same_game_repaints_after_confirmed_sleep_before_or_after_its_first_frame() {
    for painted in [true, false] {
        game(|feed, port| {
            let mut d = Dock::new();
            if painted {
                d.send_to_worker(feed);
                d.tick().unwrap();
                assert_eq!(d.colors(), [[255, 0, 0]; 2]);
            }
            // No explicit invalidation. The one-second sensor cache must
            // never authorize a write while only the keyboard is awake.
            d.slots.set(ASLEEP);
            paint(port, 0xff00);
            for _ in 0..2 {
                d.send_to_worker(feed);
                d.tick().unwrap();
                assert!(d.worker.games.yielded.is_empty());
            }
            let mut awake = BOTH;
            awake[4] = 0; // Keyboard sleep does not replace a radio child.
            d.slots.set(awake);
            d.send_to_worker(feed);
            d.tick().unwrap();
            assert_eq!(d.colors(), [[0, 255, 0]; 2]);
            d.worker.pause_games().unwrap();
            assert_eq!(d.colors(), [[4, 5, 6]; 2]);
        })
    }
}

#[test]
fn edit_during_sleep_dismisses_the_game_until_it_disconnects() {
    game(|feed, _| {
        let mut d = Dock::new();
        d.slots.set(ASLEEP);
        d.send_to_worker(feed);
        d.tick().unwrap();
        d.worker.yield_game_pid(DOCK).unwrap();
        d.slots.set(BOTH);
        d.send_to_worker(feed);
        assert!(!d.worker.games.current.contains_key(&Output::Mouse));
        assert!(!d.worker.live.animated());
        assert_eq!(d.colors(), [[4, 5, 6]; 2]);
        assert_eq!(d.writes.get(), 0);
        d.send_to_worker(&Feed::default());
        assert!(!d.worker.games.active());
    })
}

#[test]
fn stopping_a_painted_game_during_sleep_never_restores_or_reclaims_a_child() {
    game(|feed, _| {
        let mut d = Dock::new();
        d.send_to_worker(feed);
        d.tick().unwrap();
        let before = d.writes.get();
        d.slots.set(ASLEEP);
        d.tick().unwrap();
        // A restore was deliberately declined. The edit still has priority.
        assert!(d.worker.yield_game_pid(DOCK).is_err());
        d.slots.set(BOTH);
        d.send_to_worker(feed);
        assert!(!d.worker.live.animated());
        assert_eq!(d.writes.get(), before);
    })
}

#[test]
fn stale_dock_game_never_writes_a_frame_or_restores_over_a_change() {
    game(|feed, port| {
        for change in [
            "unplug", "slot", "profile", "moved", "repaired", "removed", "level", "color",
        ] {
            let mut d = Dock::new();
            paint(port, 0xff);
            d.send_to_worker(feed);
            d.tick().unwrap();
            d.slots.set(ASLEEP);
            d.tick().unwrap();
            paint(port, 0xff00);
            d.send_to_worker(feed);
            d.slots.set(BOTH);
            let zone = route(DOCK).model.zones.last().unwrap().0;
            match change {
                "unplug" => {
                    d.worker
                        .arrivals
                        .insert(DOCK, Unit::new(DOCK, b"replacement", 2));
                    d.worker.reconcile_device_lighting();
                }
                "slot" => d.profile.borrow_mut().id = 3,
                "profile" => d.profile.borrow_mut().identity = Some([7; 16]),
                "moved" => d.slots.set([2, 1, 2, 0x5c, 1, 0, 0xe8]),
                "repaired" => d.slots.set([2, 1, 0, 0xa8, 1, 2, 0x5c]),
                "removed" => d.slots.set([2, 0, 255, 255, 1, 2, 0x5c]),
                "level" => {
                    d.worker
                        .link
                        .as_mut()
                        .unwrap()
                        .request(MOUSE, 15, 4, 3, &[0, zone, 59])
                        .unwrap();
                }
                "color" => {
                    let effect = Light {
                        effect: 1,
                        rgb: [7, 8, 9],
                        ..Light::for_zone(zone)
                    };
                    let data = crate::device::effect_data(0, zone, effect);
                    d.worker
                        .link
                        .as_mut()
                        .unwrap()
                        .request(MOUSE, 15, 2, data.len() as u8, &data)
                        .unwrap();
                }
                _ => unreachable!(),
            }
            let prior = d.writes.get();
            assert!(d.tick().is_err(), "{change}");
            assert!(!d.worker.live.animated());
            d.slots.set(BOTH);
            d.send_to_worker(feed);
            assert!(d.worker.games.current.is_empty(), "{change}");
            assert_eq!(d.writes.get(), prior, "{change}");
        }
    })
}

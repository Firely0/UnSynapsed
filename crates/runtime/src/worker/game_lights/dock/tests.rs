use super::*;
use crate::{
    chroma::testing::{registration, send, with_server},
    simulation,
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const EMPTY: [u8; 7] = [2, 0, 255, 255, 0, 255, 255];
const V2: [u8; 7] = [2, 1, 0, 0xa8, 0, 2, 0x5c];
const V3: [u8; 7] = [2, 1, 0, 0xe8, 0, 255, 255];

struct Fixture {
    worker: Session,
    slots: Rc<Cell<[u8; 7]>>,
    writes: Rc<RefCell<Vec<[u8; 3]>>>,
    unit: Unit,
}

impl Fixture {
    fn new(slots: [u8; 7]) -> (Self, Link) {
        let slots = Rc::new(Cell::new(slots));
        let writes = Rc::new(RefCell::new(Vec::new()));
        let mut link = simulation::game_dock({
            let slots = slots.clone();
            let writes = writes.clone();
            move |d| {
                assert_eq!(d[1], BASE);
                match (d[6], d[7]) {
                    (0, 0xbf) => (),
                    (15, 0x84 | 0x82) => assert_eq!(d[9], DOCK_ZONE),
                    (15, 2) => {
                        assert_eq!(d[8..14], [0, DOCK_ZONE, 1, 0, 0, 1]);
                        writes.borrow_mut().push([d[14], d[15], d[16]]);
                    }
                    _ => panic!("unexpected base request {:?}", &d[..14]),
                }
                (slots.get(), Slot::named(1, "unused"))
            }
        })
        .unwrap();
        let unit = Unit::new(DOCK, b"base", 1);
        let pairing = Inventory::read(&mut link).unwrap();
        let mut worker = Session {
            usb: vec![DOCK],
            arrivals: [(DOCK, unit)].into(),
            receiver_slots: [(DOCK, pairing)].into(),
            ..Default::default()
        };
        worker.reconcile_device_lighting();
        (
            Self {
                worker,
                slots,
                writes,
                unit,
            },
            link,
        )
    }
    fn poll(&mut self, feed: &Feed, link: Option<Link>) -> Result<()> {
        simulation::with_control_links(link.into_iter().collect(), || {
            self.worker.game_lights(feed, &AtomicBool::new(false))
        })
    }
}

fn game(run: impl FnOnce(&Feed, u16)) {
    let _policy = scenes::install_device_lighting(Default::default());
    with_server(|feed, discovery| {
        let id = send(
            discovery,
            "POST",
            "/razer/chromasdk",
            &registration("Colors", "game"),
        );
        let port = id["sessionid"].as_u64().unwrap() as u16;
        let colors = json!({"effect":"CHROMA_CUSTOM","param":[0x112233,1,2,3,4]});
        assert_eq!(
            send(port, "PUT", "/chromasdk/chromalink", &colors)["result"],
            0
        );
        run(feed, port);
    });
}

#[test]
fn dock_link_from_rest_restores_the_native_color_without_child_or_profile_commands() {
    for pair in [EMPTY, V2, V3] {
        game(|feed, port| {
            let (mut f, link) = Fixture::new(pair);
            if pair == V3 {
                let mut cable = simulation::mock(false);
                cable.pid = WIRED;
                f.worker.usb.push(WIRED);
                f.worker
                    .arrivals
                    .insert(WIRED, Unit::new(WIRED, b"cable", 2));
                f.worker.link = Some(cable);
                f.worker.observed_slot = Some(1);
                f.worker.reconcile_device_lighting();
            }
            f.poll(feed, Some(link)).unwrap();
            assert_eq!(*f.writes.borrow(), [[0x33, 0x22, 0x11]]);
            assert!(f.worker.games.owns_pid(DOCK));
            assert!(!f.worker.games.owns_target(Target::Dock));
            f.worker.games.interrupted(&f.worker.live, &f.worker.panels);
            f.worker.games.forget_dedicated();
            f.worker.retain_lighting(&f.worker.usb.clone());
            f.poll(feed, None).unwrap();
            assert!(f.worker.games.owns_pid(DOCK));
            assert_eq!(
                send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
                0
            );
            f.poll(feed, None).unwrap();
            assert_eq!(*f.writes.borrow(), [[0x33, 0x22, 0x11], [4, 5, 6]]);
            assert!(!f.worker.games.active());
        });
    }
}

#[test]
fn manual_release_dismisses_the_same_game_and_does_not_restore_twice() {
    for explicit in [true, false] {
        game(|feed, _| {
            let (mut f, link) = Fixture::new(EMPTY);
            f.poll(feed, Some(link)).unwrap();
            assert!(f.worker.changes_game_base(&Job::Unpair(DOCK, DONGLE)));
            assert!(!f.worker.changes_game_base(&Job::DockLight(f.unit, None)));
            if explicit {
                f.worker
                    .release_local_lighting(
                        &LightingRelease::Device(f.unit),
                        Instant::now() + Duration::from_secs(5),
                        false,
                    )
                    .unwrap();
            } else {
                f.worker.before_lighting_change(&Job::Open(DOCK)).unwrap();
            }
            f.worker.games.forget_dedicated();
            f.poll(feed, None).unwrap();
            f.worker.pause_games().unwrap();
            assert_eq!(*f.writes.borrow(), [[0x33, 0x22, 0x11], [4, 5, 6]]);
        });
    }
}

#[test]
fn changed_receiver_or_arrival_rejects_both_the_frame_and_the_rollback() {
    for swapped in [true, false] {
        game(|feed, _| {
            let (mut f, link) = Fixture::new(EMPTY);
            f.poll(feed, Some(link)).unwrap();
            if swapped {
                f.worker.arrivals.insert(DOCK, Unit::new(DOCK, b"base", 2));
                f.worker.reconcile_device_lighting();
            } else {
                f.slots.set(V2);
            }
            assert!(f.worker.pause_games().is_err());
            assert!(!f.worker.games.active());
            assert_eq!(f.writes.borrow().len(), 1);
        });
    }
}

#[test]
fn absent_ambiguous_or_blocked_arrivals_do_not_open_a_base() {
    game(|feed, _| {
        let (mut f, _) = Fixture::new(V3);
        f.worker.reset_lighting.insert((DOCK, f.unit));
        f.poll(feed, None).unwrap();
        f.worker.reset_lighting.clear();
        f.worker.usb.push(DOCK);
        f.poll(feed, None).unwrap();
        f.worker.usb.pop();
        #[cfg(windows)]
        {
            use crate::catalog::dynamic_lighting::Owner;
            f.worker.owners.insert(DONGLE, Owner::Windows);
            f.poll(feed, None).unwrap();
            f.worker.owners.clear();
        }
        f.worker.arrivals.clear();
        f.poll(feed, None).unwrap();
        assert!(f.writes.borrow().is_empty());
        assert!(!f.worker.games.active());
    });
}

//! Preserve ordinary SDK priority and ownership while rendering a private
//! worker copy. Synthetic button edges, no operating-system input calls.
use super::*;
use crate::{
    catalog::units::Unit,
    chroma::{
        reactive::{Player, Route},
        testing::{registration, send, with_reactive_client},
    },
    studio::trigger::{Keys, MouseButton},
};
use serde_json::json;
use std::{cell::Cell, rc::Rc};

const OUTPUT: u16 = 0x026c;
const OUT: Output = Output::Product(OUTPUT);
const SOURCE: u16 = 0x008a;

fn setup(session: u64) -> (Session, Route) {
    let route = Route {
        session,
        source: Unit::new(SOURCE, b"direct", 2),
        layout: 0,
        output: Unit::new(OUTPUT, b"board", 3),
        keys: Keys::Mouse {
            model: SOURCE,
            buttons: [MouseButton::Forward].into(),
        },
    };
    let mut worker = Session {
        arrivals: [(SOURCE, route.source), (OUTPUT, route.output)].into(),
        usb: vec![SOURCE, OUTPUT],
        ..Default::default()
    };
    #[cfg(windows)]
    for pid in worker.usb.iter().copied() {
        worker
            .owners
            .insert(pid, crate::catalog::dynamic_lighting::Owner::App);
    }
    worker.reconcile_device_lighting();
    (worker, route)
}

fn request(port: u16) {
    let body = json!({"effect":"CHROMA_REACTIVE","param":{"duration":3,"color":0x663300}});
    assert_eq!(send(port, "PUT", "/chromasdk/keyboard", &body)["result"], 0);
}

fn sample(worker: &mut Session, feed: &Feed) -> Option<Paint> {
    let snapshot = feed.snapshot();
    let mut requested = Requests::new();
    if let Some(paint) = snapshot.product(&PRODUCTS[&OUTPUT])
        && worker.games.allows(OUT, OUTPUT, paint)
    {
        requested.insert(OUT, (OUTPUT, Cow::Borrowed(paint)));
    }
    worker.apply_reactive(&mut requested);
    requested.remove(&OUT).map(|(_, p)| p.into_owned())
}

#[test]
fn approved_worker_reads_only_while_it_keeps_both_arrivals_and_the_live_claim() {
    with_reactive_client(OUTPUT, |feed, port, id| {
        for change in 0..7 {
            scenes::with_device_lighting(Default::default(), || {
                let (mut worker, route) = setup(id);
                let (owner, ticket) = feed.allow_reactive(&route, true).unwrap();
                let reads = Rc::new(Cell::new(0));
                let count = reads.clone();
                let mut player = Player::new(ticket);
                player.simulate(move || {
                    count.set(count.get() + 1);
                    Ok(true)
                });
                worker.games.reactive = Some(player);
                assert!(sample(&mut worker, feed).is_none());
                assert_eq!(reads.get(), 0);
                request(port);
                let (mut unrelated, _) = setup(id);
                assert!(sample(&mut unrelated, feed).is_none());
                assert_eq!(reads.get(), 0);
                let flash = sample(&mut worker, feed).expect("approved response");
                assert_eq!(flash.frame.zone(1, 0, 1), [0, 51, 102]);
                assert!(owner.update(true));
                assert_eq!(reads.get(), 1);
                match change {
                    0 => {
                        worker
                            .arrivals
                            .insert(SOURCE, Unit::new(SOURCE, b"direct", 3));
                    }
                    1 => {
                        worker
                            .arrivals
                            .insert(OUTPUT, Unit::new(OUTPUT, b"board", 4));
                    }
                    2 => {
                        worker.reset_lighting.insert((OUTPUT, route.output));
                    }
                    3 => {
                        worker.games.yielded.insert((OUT, OUTPUT, id));
                    }
                    4 => {
                        owner.update(false);
                    }
                    5 => {
                        worker.manage_lighting(false);
                    }
                    _ => {
                        #[cfg(windows)]
                        worker
                            .owners
                            .insert(OUTPUT, crate::catalog::dynamic_lighting::Owner::Windows);
                        #[cfg(not(windows))]
                        worker.usb.retain(|&p| p != OUTPUT);
                    }
                }
                assert!(sample(&mut worker, feed).is_none());
                assert_eq!(reads.get(), 1);
                assert!(!owner.update(true));
                assert!(worker.games.reactive.is_none());
                assert!(!feed.snapshot().active());
            })
        }
    })
}

#[test]
fn priority_takeover_cancels_the_response_and_cannot_renew_it_later() {
    use serde_json::Value;
    crate::chroma::testing::with_server(|feed, discovery| {
        let mut inventory = crate::chroma::Inventory::default();
        inventory.add(&PRODUCTS[&OUTPUT]);
        feed.configure(inventory, &Default::default());
        let open = |name| {
            let mut body = registration(name, "game");
            body["unsynapsed_reactive"] = json!(1);
            send(discovery, "POST", "/razer/chromasdk", &body)["sessionid"]
                .as_u64()
                .unwrap() as u16
        };
        let port = open("Response");
        let id = feed.applications()[0].session;
        let other = open("Foreground");
        scenes::with_device_lighting(Default::default(), || {
            let (mut worker, route) = setup(id);
            let (owner, ticket) = feed.allow_reactive(&route, true).unwrap();
            let mut player = Player::new(ticket);
            player.simulate(|| Ok(true));
            worker.games.reactive = Some(player);
            request(port);
            assert!(sample(&mut worker, feed).unwrap().reactive());
            let static_frame = json!({"effect":"CHROMA_STATIC","param":{"color":0x00ff00}});
            assert_eq!(
                send(other, "PUT", "/chromasdk/keyboard", &static_frame)["result"],
                0
            );
            let newer = sample(&mut worker, feed).unwrap();
            assert!(!newer.reactive());
            assert_eq!(newer.frame.zone(1, 0, 1), [0, 255, 0]);
            assert!(!owner.update(true));
            assert_eq!(
                send(other, "DELETE", "/chromasdk", &Value::Null)["result"],
                0
            );
            assert!(sample(&mut worker, feed).is_none());
        })
    })
}

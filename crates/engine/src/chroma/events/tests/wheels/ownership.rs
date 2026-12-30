use super::*;
use crate::chroma::{Inventory, Policy, Rules, api::EXPIRY, control::FOCUS_FRESH};

fn setup() -> (Feed, Session) {
    let feed = Feed::default();
    feed.state().listening = true;
    feed.configure(Inventory::classes(63), &Rules::new());
    let session = Session::open(&feed, &testing::registration("Race", "game")).unwrap();
    (feed, session)
}

fn fire(session: &mut Session, name: &str) {
    let result = session.command("POST", "/chromasdk/event", &json!({"name":name}));
    assert_eq!(result["result"], 0);
}

fn focus(session: &mut Session, foreground: bool) {
    let reply = session.command(
        "PUT",
        "/chromasdk/heartbeat",
        &json!({"foreground":foreground}),
    );
    assert!(reply["tick"].is_number());
}

fn playing(feed: &Feed, id: u64) -> u8 {
    feed.state().clients[&id].events.wheel_mask()
}

#[test]
fn losing_reported_focus_or_renewing_late_requires_a_fresh_surface() {
    let (feed, mut game) = setup();
    fire(&mut game, "@Focus_ON");
    fire(&mut game, ROAD);
    fire(&mut game, WATER);
    assert_eq!(playing(&feed, game.id), 63);
    focus(&mut game, false);
    focus(&mut game, true);
    assert_eq!(playing(&feed, game.id), 0);
    assert_eq!(
        mask(&feed.state().clients[&game.id].events, "@Focus_ON"),
        63
    );
    fire(&mut game, MUD);
    let last = feed.state().clients[&game.id].last_focus.unwrap();
    feed.state()
        .settle_wheels(last + FOCUS_FRESH - Duration::from_millis(1), 0);
    assert_eq!(playing(&feed, game.id), 63);
    feed.state().settle_wheels(last + FOCUS_FRESH, 0);
    assert_eq!(playing(&feed, game.id), 0);
    focus(&mut game, true);
    fire(&mut game, GRASS);
    feed.state().clients.get_mut(&game.id).unwrap().last_focus = Some(Instant::now() - FOCUS_FRESH);
    focus(&mut game, true);
    assert_eq!(playing(&feed, game.id), 0);
    focus(&mut game, false);
    fire(&mut game, ROAD);
    focus(&mut game, true);
    assert_eq!(playing(&feed, game.id), 0);
    fire(&mut game, WATER);
    assert_eq!(playing(&feed, game.id), 63);
}

#[test]
fn paused_excluded_disconnected_and_previewed_classes_do_not_restart_on_return() {
    let (feed, mut game) = setup();
    let apply = |classes, paused, excluded| {
        let policy = Policy {
            paused,
            excluded,
            ..Policy::default()
        };
        feed.configure(
            Inventory::classes(classes),
            &Rules::from([("Race".into(), policy)]),
        );
    };
    fire(&mut game, ROAD);
    apply(63, false, KEYBOARD);
    fire(&mut game, WATER);
    apply(63, false, 0);
    assert_eq!(playing(&feed, game.id), 63 & !KEYBOARD);
    apply(63 & !MOUSE, false, 0);
    apply(63, false, 0);
    assert_eq!(playing(&feed, game.id), 63 & !(KEYBOARD | MOUSE));
    drop(feed.audition(link_clip()).unwrap());
    assert_eq!(playing(&feed, game.id), 63 & !(KEYBOARD | MOUSE | LINK));
    apply(63, true, 0);
    fire(&mut game, MUD);
    apply(63, false, 0);
    assert!(!feed.snapshot().active());
    fire(&mut game, WATER);
    assert_eq!(playing(&feed, game.id), 63);
}

#[test]
fn takeover_releases_only_covered_classes_even_without_an_intervening_snapshot() {
    let (feed, mut first) = setup();
    fire(&mut first, GRASS);
    let mut other = Session::open(&feed, &testing::registration("Other", "game")).unwrap();
    assert_eq!(playing(&feed, first.id), 63);
    let stored = other.command("POST", "/chromasdk/keyboard", &testing::color(9));
    assert_eq!(playing(&feed, first.id), 63);
    assert_eq!(
        other.command("PUT", "/chromasdk/effect", &stored)["result"],
        0
    );
    assert_eq!(
        other.command("PUT", "/chromasdk/mouse", &testing::color(8))["result"],
        0
    );
    other.close();
    let frame = feed.snapshot();
    assert!(frame.get(Kind::Keyboard).is_none());
    assert!(frame.get(Kind::Mouse).is_none());
    assert_eq!(frame.get(Kind::Link).unwrap().owner, first.id);
    fire(&mut first, ROAD);
    let mut other = Session::open(&feed, &testing::registration("Later", "game")).unwrap();
    fire(&mut other, "@Idle_Blue");
    fire(&mut first, WATER);
    other.close();
    assert!(!feed.snapshot().active());
}

#[test]
fn one_targeted_claim_leaves_uncovered_devices_running() {
    use crate::catalog::PRODUCTS;
    let (feed, mut first) = setup();
    let devices = |pids: &[u16]| {
        let mut inventory = Inventory::default();
        for pid in pids {
            inventory.add_model(&PRODUCTS[pid]);
        }
        feed.configure(inventory, &Rules::new());
    };
    devices(&[0x0203, 0x0227]);
    fire(&mut first, ROAD);
    let mut other = Session::open(&feed, &testing::registration("Other", "game")).unwrap();
    let model = "/chromasdk/devid=2EA1BB63-CA28-428D-9F06-196B88330BBB";
    assert_eq!(other.command("PUT", model, &testing::color(7))["result"], 0);
    let snapshot = feed.snapshot();
    assert_eq!(
        snapshot.product(&PRODUCTS[&0x0203]).unwrap().owner,
        other.id
    );
    assert_eq!(
        snapshot.product(&PRODUCTS[&0x0227]).unwrap().owner,
        first.id
    );
    devices(&[0x0203]);
    other.close();
    devices(&[0x0203, 0x0227]);
    assert!(feed.snapshot().get(Kind::Keyboard).is_none());
}

#[test]
fn expiry_deletion_and_listener_exit_drop_all_surface_layers() {
    for expire in [false, true] {
        let (feed, mut game) = setup();
        fire(&mut game, MUD);
        fire(&mut game, WATER);
        assert!(feed.snapshot().active());
        if expire {
            assert!(!game.expired(game.last + EXPIRY - Duration::from_millis(1)));
            assert!(game.expired(game.last + EXPIRY));
            game.last = Instant::now() - EXPIRY;
            assert_eq!(
                game.command("PUT", "/chromasdk/heartbeat", &json!({}))["result"],
                1168
            );
        } else {
            assert_eq!(
                game.command("DELETE", "/chromasdk", &json!({}))["result"],
                0
            );
        }
        assert!(feed.applications().is_empty());
        assert!(!feed.snapshot().active());
    }
    // The isolated listener exits with an active registration. The harness
    // joins the service and verifies that the entire feed is empty.
    testing::with_server(|feed, port| {
        let info = testing::registration("Race", "game");
        let id = testing::send(port, "POST", "/razer/chromasdk", &info)["sessionid"]
            .as_u64()
            .unwrap() as u16;
        for name in [GRASS, WATER] {
            assert_eq!(
                testing::send(id, "POST", "/chromasdk/event", &json!({"name":name}))["result"],
                0
            );
        }
        assert!(feed.snapshot().active());
    });
}

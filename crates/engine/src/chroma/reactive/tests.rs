use super::*;
use crate::chroma::{
    Inventory, Policy, Rules,
    api::Session,
    model_guid,
    testing::{color, registration, send, with_server},
};
use serde_json::{Value, json};
use std::{cell::Cell, rc::Rc, time::Duration};

const BOARD: u16 = 0x026c;
const MOUSE: u16 = 0x005c;
const KEYBOARD: &str = "/chromasdk/keyboard";
const POINTER: &str = "/chromasdk/mouse";
const APPLY: &str = "/chromasdk/effect";

fn inventory(models: &[u16]) -> Inventory {
    let mut inventory = Inventory::default();
    for &model in models {
        inventory.add(&PRODUCTS[&model]);
    }
    inventory
}
fn route(session: u64, output: u16) -> Route {
    Route {
        session,
        source: Unit::new(0x008a, b"pointer", 6),
        keys: Keys::Mouse {
            model: 0x008a,
            buttons: [trigger::MouseButton::Back].into(),
        },
        layout: 0,
        output: Unit::new(output, b"lighting", 7),
    }
}
fn open(feed: &Feed) -> Session {
    let client = Session::open(feed, &registration("Test", "game")).unwrap();
    let mut s = feed.state();
    s.listening = true;
    s.clients.get_mut(&client.id).unwrap().reactive.eligible = true;
    drop(s);
    client
}
fn response() -> Value {
    json!({"effect":"CHROMA_REACTIVE","param":{"duration":2,"color":0x143cfa}})
}
fn patch(led: u32) -> Value {
    json!({"effect":"USC_MOUSE_LED","param":{"led":led,"value":response()}})
}

#[test]
fn native_registration_offers_a_separate_choice_and_never_grants_it() {
    with_server(|feed, discovery| {
        feed.configure(inventory(&[BOARD]), &Rules::new());
        for flag in [Value::Null, json!(true), json!(2), json!(1)] {
            let mut info = registration("Cooperating app", "application");
            info["unsynapsed_reactive"] = flag.clone();
            let joined = send(discovery, "POST", "/razer/chromasdk", &info);
            let eligible = flag == 1;
            assert_eq!(joined["unsynapsed_reactive"] == 1, eligible);
            let port = joined["sessionid"].as_u64().unwrap() as u16;
            assert_eq!(feed.applications()[0].reactive_source, eligible);
            let apply = |method| send(port, method, KEYBOARD, &response());
            assert_eq!(apply("PUT")["result"], if eligible { 50 } else { 87 });
            let id = apply("POST");
            assert_eq!(id["result"], if eligible { 0 } else { 87 });
            if eligible {
                assert_eq!(send(port, "PUT", APPLY, &id)["result"], 50);
            }
            assert!(feed.applications()[0].last_frame_age.is_none());
            assert!(!feed.snapshot().active());
            assert_eq!(
                send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
                0
            );
        }
    })
}

#[test]
fn class_inputs_have_no_device_selector_and_bad_parameters_are_atomic() {
    let feed = Feed::default();
    let mut client = open(&feed);
    let mut invalid = Vec::new();
    for value in [
        json!(0),
        json!(-1),
        json!(4),
        json!(1.5),
        json!(null),
        json!("1"),
    ] {
        let mut input = response();
        input["param"]["duration"] = value;
        invalid.push(input);
    }
    for key in ["key", "button", "source", "location", "selector", "pid"] {
        let mut input = response();
        input["param"][key] = json!(1);
        invalid.push(input);
    }
    invalid.push(json!({"effect":"CHROMA_REACTIVE","param":{"duration":3,"color":0x1000000}}));
    invalid.extend([patch(0), patch(18)]);
    for input in invalid {
        let group = json!({"effects":[response(),input]});
        assert_eq!(client.command("POST", POINTER, &group)["result"], 87);
    }
    for class in ["headset", "mousepad", "chromalink"] {
        assert_eq!(
            client.command("PUT", &format!("/chromasdk/{class}"), &response())["result"],
            87
        );
    }
    for class in ["mouse", "keyboard", "keypad"] {
        let mut group = vec![];
        for mode in [1, 2, 3] {
            let mut input = response();
            input["param"]["duration"] = json!(mode);
            group.push(input);
        }
        let stored = client.command(
            "POST",
            &format!("/chromasdk/{class}"),
            &json!({"effects":group}),
        );
        assert_eq!(stored["results"].as_array().unwrap().len(), 3);
    }
    assert_eq!(client.command("POST", KEYBOARD, &patch(1))["result"], 87);
    assert!(!feed.snapshot().active());
}

#[test]
fn consent_is_for_one_direct_device_and_one_registration() -> Result<()> {
    let feed = Feed::default();
    let mut client = open(&feed);
    let mut other = open(&feed);
    let choice = route(client.id, BOARD);
    assert!(feed.allow_reactive(&choice, true).is_err());
    feed.configure(inventory(&[BOARD, BOARD]), &Rules::new());
    assert!(feed.allow_reactive(&choice, true).is_err());
    feed.configure(inventory(&[BOARD, MOUSE]), &Rules::new());
    assert!(feed.allow_reactive(&choice, false).is_err());
    for target in [
        0x0069, 0x00b9, 0x00ab, 0x00e7, 0x00f1, 0x0f09, 0x0046, 0x0504,
    ] {
        assert_eq!(destination(target), None, "{target:04X}");
    }
    {
        let mut wrong = choice.clone();
        wrong.source = Unit::paired(wrong.source.pid, b"other");
        assert!(feed.allow_reactive(&wrong, true).is_err());
        wrong.source = choice.source;
        wrong.output = Unit::paired(wrong.output.pid, b"other");
        assert!(feed.allow_reactive(&wrong, true).is_err());
        wrong.output = choice.output;
        wrong.keys = Keys::Any;
        assert!(feed.allow_reactive(&wrong, true).is_err());
    }
    let (owner, ticket) = feed.allow_reactive(&choice, true)?;
    assert_eq!(other.command("PUT", KEYBOARD, &response())["result"], 50);
    assert_eq!(client.command("PUT", POINTER, &response())["result"], 50);
    assert!(!feed.snapshot().active());
    assert_eq!(client.command("PUT", KEYBOARD, &response())["result"], 0);
    let snap = feed.snapshot();
    assert!(snap.get(Kind::Keyboard).is_none());
    assert!(snap.product(&PRODUCTS[&BOARD]).unwrap().reactive());
    assert!(snap.product(&PRODUCTS[&0x0228]).is_none());
    assert!(owner.update(true));
    assert!(!owner.update(false));
    assert!(!feed.snapshot().active());
    assert!(!Player::new(ticket).valid(|_| true));
    assert_eq!(client.command("PUT", KEYBOARD, &response())["result"], 50);
    Ok(())
}

#[test]
fn only_the_local_output_sees_the_fade_and_never_another_arrival() -> Result<()> {
    let feed = Feed::default();
    feed.configure(inventory(&[BOARD]), &Rules::new());
    let mut client = open(&feed);
    let choice = route(client.id, BOARD);
    let saved = client.command("POST", KEYBOARD, &response());
    let (owner, ticket) = feed.allow_reactive(&choice, true)?;
    assert_eq!(client.command("PUT", APPLY, &saved)["result"], 0);
    let mut player = Player::new(ticket);
    let reads = Rc::new(Cell::new(0));
    let count = reads.clone();
    player.simulate(move || {
        count.set(count.get() + 1);
        Ok(count.get() == 2)
    });
    let frame = || feed.snapshot().product(&PRODUCTS[&BOARD]).unwrap().clone();
    let status = client.command("GET", "/chromasdk/status", &Value::Null);
    let live = |u| u == choice.output || u == choice.source;
    let replaced = Unit::new(BOARD, b"lighting", 8);
    assert!(!frame().can_paint(BOARD, Some(choice.output)));
    assert!(
        player
            .render(BOARD, &mut frame(), |u| u == replaced || u == choice.source)
            .is_err()
    );
    assert!(
        player
            .render(BOARD, &mut frame(), |u| u == choice.output)
            .is_err()
    );
    assert!(player.render(0x0228, &mut frame(), live).is_err());
    assert_eq!(reads.get(), 0);
    let start = Instant::now();
    let mut sample = |ms| {
        let mut paint = frame();
        player
            .render_at(BOARD, &mut paint, live, || {
                start + Duration::from_millis(ms)
            })
            .unwrap();
        paint.frame.zone(1, 0, 1)
    };
    assert_eq!(sample(0), [0; 3]);
    assert_eq!(sample(1), [250, 60, 20]);
    assert_eq!(frame().frame.zone(1, 0, 1), [0; 3]);
    assert_eq!(sample(751), [125, 30, 10]);
    assert_eq!(sample(1501), [0; 3]);
    assert_eq!(sample(1502), [0; 3]);
    assert_eq!(
        status,
        client.command("GET", "/chromasdk/status", &Value::Null)
    );
    let mut old = frame();
    player.render(BOARD, &mut old, live)?;
    assert!(old.can_paint(BOARD, Some(choice.output)));
    assert!(!old.can_paint(BOARD, Some(replaced)));
    assert!(!old.can_paint(BOARD, None));
    assert!(player.render(BOARD, &mut old, live).is_err());
    client.close();
    assert!(!old.can_paint(BOARD, Some(choice.output)));
    assert!(!owner.update(true));
    assert!(player.render(BOARD, &mut old, live).is_err());
    assert_eq!(reads.get(), 6);
    Ok(())
}

#[test]
fn a_patch_uses_its_own_mouse_base_and_loses_consent_on_an_ordinary_paint() -> Result<()> {
    let feed = Feed::default();
    feed.configure(inventory(&[MOUSE]), &Rules::new());
    let mut client = open(&feed);
    let model = format!("/chromasdk/devid={}", model_guid(MOUSE).unwrap());
    let choice = route(client.id, MOUSE);
    let (owner, ticket) = feed.allow_reactive(&choice, true)?;
    let mut player = Player::new(ticket);
    player.simulate(|| Ok(true));
    assert_eq!(client.command("PUT", &model, &patch(1))["result"], 87);
    assert_eq!(client.command("PUT", POINTER, &patch(1))["result"], 50);
    assert_eq!(
        client.command("PUT", POINTER, &color(0xff0000))["result"],
        0
    );
    assert_eq!(client.command("PUT", POINTER, &patch(1))["result"], 0);
    let mut private = feed.snapshot().product(&PRODUCTS[&MOUSE]).unwrap().clone();
    player.render(MOUSE, &mut private, |_| true)?;
    assert_eq!(private.frame.zone(1, 0, 2), [250, 60, 20]);
    assert_eq!(private.frame.zone(4, 1, 2), [0, 0, 255]);
    assert_eq!(client.command("PUT", &model, &response())["result"], 0);
    assert!(owner.update(true));
    assert_eq!(client.command("PUT", &model, &color(0x00ff00))["result"], 0);
    assert!(!owner.update(true));
    assert!(player.render(MOUSE, &mut private, |_| true).is_err());
    assert_eq!(
        feed.snapshot()
            .product(&PRODUCTS[&MOUSE])
            .unwrap()
            .frame
            .zone(1, 0, 2),
        [0, 255, 0]
    );
    Ok(())
}

#[test]
fn pause_lost_inventory_replacement_and_worker_stop_all_require_fresh_approval() -> Result<()> {
    let feed = Feed::default();
    let mut client = open(&feed);
    let request = route(client.id, BOARD);
    for policy in [
        Policy {
            paused: true,
            ..Default::default()
        },
        Policy {
            excluded: Kind::Keyboard.bit(),
            ..Default::default()
        },
        Policy::default(),
    ] {
        feed.configure(inventory(&[BOARD]), &Rules::new());
        let (owner, ticket) = feed.allow_reactive(&request, true)?;
        assert_eq!(client.command("PUT", KEYBOARD, &response())["result"], 0);
        let current = if policy == Policy::default() {
            Inventory::default()
        } else {
            inventory(&[BOARD])
        };
        feed.configure(current, &Rules::from([("Test".into(), policy)]));
        assert!(!owner.update(true));
        assert!(!Player::new(ticket).valid(|_| true));
        feed.configure(inventory(&[BOARD]), &Rules::new());
        assert!(!feed.snapshot().active());
        assert_eq!(client.command("PUT", KEYBOARD, &response())["result"], 50);
    }
    let (old, old_ticket) = feed.allow_reactive(&request, true)?;
    let (new, ticket) = feed.allow_reactive(&request, true)?;
    assert!(!old.update(true));
    drop(old_ticket);
    assert!(new.update(true));
    drop(ticket);
    assert!(!new.update(true));
    Ok(())
}

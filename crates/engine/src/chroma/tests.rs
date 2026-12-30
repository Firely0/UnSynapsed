use super::testing::{color, exercise_game, registration, send, with_server};
use super::*;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpStream,
    time::{Duration, Instant},
};

fn custom(kind: Kind, value: u32) -> Value {
    let grid = |rows, cols| vec![vec![value; cols]; rows];
    let (effect, p) = match kind {
        Kind::Keyboard => ("CHROMA_CUSTOM", json!(grid(6, 22))),
        Kind::Mouse => ("CHROMA_CUSTOM2", json!(grid(9, 7))),
        Kind::Keypad => ("CHROMA_CUSTOM", json!(grid(4, 5))),
        Kind::Mousepad => ("CHROMA_CUSTOM", json!(vec![value; 20])),
        Kind::Headset | Kind::Link => ("CHROMA_CUSTOM", json!(vec![value; 5])),
    };
    json!({"effect":effect,"param":p})
}

/// The CI job builds the client and the opt-in shared library from source.
/// Run it against the real protocol stack on ephemeral loopback ports.
#[test]
#[ignore = "requires the CMake chroma-test-client from integrations/chroma"]
fn native_bridge_end_to_end() {
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
        sync::mpsc,
        thread,
    };
    let exe = std::env::var_os("UNSYNAPSED_TEST_CHROMA_CLIENT").unwrap();
    assert!(std::path::Path::new(&exe).is_absolute());
    with_server(|feed, port| {
        feed.configure(testing::selector_inventory(), &Rules::default());
        let mut client = Command::new(&exe)
            .arg(port.to_string())
            .arg("--exercise")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = client.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut line = String::new();
            BufReader::new(output).read_line(&mut line).unwrap();
            let _ = tx.send(line);
        });
        let ready = rx.recv_timeout(Duration::from_secs(15));
        let snapshot = feed.snapshot();
        let apps = feed.applications();
        drop(client.stdin.take());
        let start = Instant::now();
        while client.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(10) {
                let _ = client.kill();
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let rc = client.wait().unwrap();
        reader.join().unwrap();
        assert!(rc.success(), "{rc:?}");
        assert_eq!(ready.unwrap().trim(), "READY active=1 connected=11");
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].sending, 63);
        let hdk = &snapshot
            .product(&crate::catalog::PRODUCTS[&0x0f09])
            .unwrap()
            .frame;
        let layout = crate::studio::layout::find(0x0f09, 0).unwrap();
        for (i, cell) in layout.cells.iter().enumerate() {
            let address = cell.leds[0];
            assert_eq!(
                hdk.cell(layout, cell, i),
                [(address / 32) as u8, (address % 32) as u8, 0x33]
            );
        }
        for kind in Kind::ALL {
            let frame = &snapshot.get(kind).unwrap().frame;
            if kind == Kind::Keyboard {
                let map = crate::studio::layout::find(0x0227, 1).unwrap();
                let (i, w) = map
                    .cells
                    .iter()
                    .enumerate()
                    .find(|(_, cell)| cell.key == Some(26))
                    .unwrap();
                assert_eq!(frame.cell(map, w, i), [255, 0, 0]);
            } else {
                assert_eq!(frame.zone(1, 0, 1), [10, 20, 30], "{kind:?}");
            }
        }
        assert!(!feed.snapshot().active());
        assert!(feed.applications().is_empty());
        editor::tests::native_dialog(feed, port, &exe);
        for mode in [
            "--selectors",
            "--plugin",
            "--animation",
            "--editing",
            "--palette",
            "--numeric",
            "--forwarding",
            "--timeline",
            "--legacy-effects",
            "--mixed-host",
            "--revision-host",
            "--layers",
        ] {
            let mut child = Command::new(&exe)
                .arg(port.to_string())
                .arg(mode)
                .stdin(Stdio::null())
                .spawn()
                .unwrap();
            let start = Instant::now();
            while child.try_wait().unwrap().is_none() {
                if start.elapsed() > Duration::from_secs(15) {
                    let _ = child.kill();
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert!(child.wait().unwrap().success(), "{mode}");
            assert!(feed.applications().is_empty(), "{mode}");
        }
    });
}

#[test]
fn every_catalog_map_accepts_only_the_right_shape_and_preserves_each_channel() {
    use crate::{catalog::PRODUCTS, studio::layout};
    let mut kinds = std::collections::BTreeSet::new();
    for model in layout::models() {
        let kind = Kind::for_product(&PRODUCTS[&model]);
        kinds.insert(kind);
        let body = custom(kind, 0x123456);
        let frame = Frame::parse(kind, &body).unwrap();
        let mut short = body.clone();
        short["param"].as_array_mut().unwrap().pop();
        assert!(Frame::parse(kind, &short).is_none());
        for (edition, map) in layout::variants(model) {
            for (i, cell) in map.cells.iter().enumerate() {
                assert_eq!(
                    frame.cell(map, cell, i),
                    [0x56, 0x34, 0x12],
                    "{model:04X}.{edition} cell {i}"
                );
                assert_eq!(
                    frame.zone(cell.region, i, map.cells.len()),
                    [0x56, 0x34, 0x12]
                );
            }
        }
    }
    assert_eq!(kinds.len(), 6);
    let mouse = Frame::parse(
        Kind::Mouse,
        &json!({"effect":"CHROMA_CUSTOM","param":(0..30).collect::<Vec<_>>()}),
    )
    .unwrap();
    assert_eq!(mouse.zone(1, 0, 1), [1, 0, 0]);
    assert_eq!(mouse.zone(4, 0, 1), [2, 0, 0]);
    assert_eq!(mouse.zone(5, 0, 1), [3, 0, 0]);
}

#[test]
fn explicit_macro_keys_and_logo_follow_the_product_layout() {
    use crate::studio::layout;
    let mut key = [[0u32; 22]; 6];
    for (n, row) in key.iter_mut().enumerate().skip(1) {
        row[0] = 0x1000000 + n as u32;
    }
    key[0][20] = 0x100ff00;
    let colors = [[99u32; 22]; 6];
    let body = json!({"effect":"CHROMA_CUSTOM_KEY","param":{"color":colors,"key":key}});
    let frame = Frame::parse(Kind::Keyboard, &body).unwrap();
    for (model, bottom, top) in [
        (0x0287, 0x602, 0x102),
        (0x028d, 0x602, 0x202),
        (0x0293, 0x500, 0),
    ] {
        let map = layout::find(model, 1).unwrap();
        let rgb = |id| {
            let i = map.cells.iter().position(|c| c.id == id).unwrap();
            frame.cell(map, &map.cells[i], i)
        };
        assert_eq!(rgb(bottom), [1, 0, 0]);
        assert_eq!(
            rgb(top),
            if model == 0x028d {
                [5, 0, 0]
            } else {
                [99, 0, 0]
            }
        );
    }
    for model in [0x0228, 0x0258] {
        let map = layout::find(model, 1).unwrap();
        let i = map
            .cells
            .iter()
            .position(|c| c.groups & (1 << 11) != 0)
            .unwrap();
        assert_eq!(frame.cell(map, &map.cells[i], i), [0, 255, 0]);
    }
}

#[test]
fn per_key_masks_include_black_and_single_zone_keyboards_see_the_same_overrides() {
    use crate::studio::layout;
    let mut key = [[0u32; 22]; 6];
    key[4][1] = 0x1000000;
    key[5][1] = 0x10000ff;
    for (name, rows, cols, offset) in [
        ("CHROMA_CUSTOM_KEY", 6, 22, 0),
        ("CHROMA_CUSTOM2", 8, 24, 1),
    ] {
        let mut colors = vec![vec![0u32; cols]; rows];
        colors[4 + offset][1 + offset] = 0xff00;
        let body = json!({"effect":name,"param":{"color":colors,"key":key}});
        let frame = Frame::parse(Kind::Keyboard, &body).unwrap();
        assert_eq!(frame.zone(0, 0, 1), [255, 0, 0]);
        let mut count = 0;
        for model in layout::models().filter(|id| crate::catalog::PRODUCTS[id].family == "Keyboard")
        {
            for (_, map) in layout::variants(model) {
                for (i, c) in map.cells.iter().enumerate() {
                    match c.key {
                        Some(224) => {
                            assert_eq!(frame.cell(map, c, i), [255, 0, 0]);
                            count += 1;
                        }
                        Some(225) => assert_eq!(frame.cell(map, c, i), [0; 3]),
                        _ => {}
                    }
                }
            }
        }
        assert!(count > 0);
    }
}

#[test]
fn keyboard_rest_complements_are_valid_only_in_the_key_plane() {
    let map = crate::studio::layout::find(0x0227, 1).unwrap();
    let (i, w) = map
        .cells
        .iter()
        .enumerate()
        .find(|(_, c)| c.key == Some(26))
        .unwrap();
    for (effect, rows, cols) in [("CHROMA_CUSTOM_KEY", 6, 22), ("CHROMA_CUSTOM2", 8, 24)] {
        let mut body = json!({"effect":effect,"param":{
            "color":vec![vec![0; cols]; rows],"key":vec![vec![0; 22]; 6]
        }});
        for mask in [0x01ff_ff00_i64, -256, 0xffff_ff00] {
            body["param"]["key"][2][3] = json!(mask);
            let frame = Frame::parse(Kind::Keyboard, &body).unwrap();
            assert_eq!(frame.cell(map, w, i), [0, 255, 255]);
            assert_eq!(frame.zone(0, 0, 1), [0, 255, 255]);
        }
        for mask in [0x0200_0000_i64, -0x0100_0001, 0xfeff_ffff, 0x1_0000_0000] {
            body["param"]["key"][2][3] = json!(mask);
            assert!(Frame::parse(Kind::Keyboard, &body).is_none());
        }
        body["param"]["key"][2][3] = json!(0);
        body["param"]["color"][2][3] = json!(-256);
        assert!(Frame::parse(Kind::Keyboard, &body).is_none());
    }
}

#[test]
fn mousepad_legacy_and_extended_frames_preserve_the_three_shared_edges() {
    let map = crate::studio::layout::find(0xc04, 0).unwrap();
    let mat = |effect: &str, n: u32| json!({"effect":effect,"param":(1..=n).collect::<Vec<_>>()});
    let old = mat("CHROMA_CUSTOM", 15);
    let new = mat("CHROMA_CUSTOM2", 20);
    let a = Frame::parse(Kind::Mousepad, &old).unwrap();
    let b = Frame::parse(Kind::Mousepad, &new).unwrap();
    for (i, cell) in map.cells.iter().enumerate() {
        let value = b.cell(map, cell, i);
        assert_eq!(
            a.cell(map, cell, i),
            if value[0] <= 15 { value } else { [0; 3] }
        );
    }
    for n in 0..20 {
        assert_eq!(a.zone(0, n, 20)[0], if n < 15 { n as u8 + 1 } else { 0 });
        assert_eq!(b.zone(0, n, 20)[0], n as u8 + 1);
    }
    for invalid in [
        mat("CHROMA_CUSTOM", 14),
        mat("CHROMA_CUSTOM", 16),
        mat("CHROMA_CUSTOM2", 15),
    ] {
        assert!(Frame::parse(Kind::Mousepad, &invalid).is_none());
    }
    let feed = Feed::default();
    let mut app = api::Session::open(&feed, &registration("Rings", "game")).unwrap();
    let batch = app.command(
        "POST",
        "/chromasdk/mousepad",
        &json!({"effects":[old, new]}),
    );
    assert_eq!(batch["results"].as_array().unwrap().len(), 2);
    assert!(!feed.snapshot().active());
}

#[test]
fn link_base_covers_the_whole_device_and_ring_starts_at_top_right() {
    let mut body = custom(Kind::Link, 0);
    body["param"][0] = json!(0xee11cc);
    let frame = Frame::parse(Kind::Link, &body).unwrap();
    for n in 0..36 {
        assert_eq!(frame.zone(0, n, 36), [0xcc, 0x11, 0xee]);
    }
    body["param"][2] = json!(1);
    let frame = Frame::parse(Kind::Link, &body).unwrap();
    assert_eq!(frame.zone(0, 1, 4), [1, 0, 0]);
    assert_eq!(frame.zone(0, 0, 1), [0xcc, 0x11, 0xee]);
    let map = crate::studio::layout::find(0xc04, 0).unwrap();
    let ring = Frame::parse(
        Kind::Mousepad,
        &json!({"effect":"CHROMA_CUSTOM","param":(0..20).collect::<Vec<_>>()}),
    )
    .unwrap();
    for (id, expected) in [
        (6, 0..=1),
        (0x406, 1..=3),
        (0x803, 6..=8),
        (0x400, 11..=14),
        (3, 16..=18),
    ] {
        let (i, cell) = map
            .cells
            .iter()
            .enumerate()
            .find(|(_, c)| c.id == id)
            .unwrap();
        let pos = ring.cell(map, cell, i)[0];
        assert!(expected.contains(&pos), "{id:04x} routed to {pos}");
    }
}

#[test]
fn unity_rest_clients_send_bare_payloads_and_nullable_effect_selectors() {
    with_server(|feed, discovery| {
        let client = send(
            discovery,
            "POST",
            "/razer/chromasdk",
            &registration("UnityPlugin", "application"),
        );
        let port = client["sessionid"].as_u64().unwrap() as u16;
        let request = |method, path: &str, data: &Value| {
            send(port, method, &format!("/chromasdk/{path}"), data)
        };
        let mut ids = Vec::new();
        for (path, kind) in [
            ("keyboard/custom", Kind::Keyboard),
            ("mouse/custom2", Kind::Mouse),
            ("mousepad/custom", Kind::Mousepad),
            ("keypad/custom", Kind::Keypad),
            ("headset/custom", Kind::Headset),
            ("chromalink/custom", Kind::Link),
        ] {
            let data = if kind == Kind::Mousepad {
                json!(vec![0x123456; 15])
            } else {
                custom(kind, 0x123456)["param"].take()
            };
            let saved = request("POST", path, &data);
            assert_eq!(saved["result"], 0, "{path}");
            assert!(feed.snapshot().get(kind).is_none());
            ids.push(saved["id"].as_str().unwrap().to_owned());
            assert_eq!(request("PUT", path, &data)["result"], 0);
            assert_eq!(
                feed.snapshot().get(kind).unwrap().frame.zone(1, 0, 1),
                [0x56, 0x34, 0x12]
            );
        }
        let keyboard = || {
            feed.snapshot()
                .get(Kind::Keyboard)
                .unwrap()
                .frame
                .zone(0, 0, 1)
        };
        assert_eq!(request("PUT", "keyboard/static", &json!(255))["result"], 0);
        assert_eq!(keyboard(), [255, 0, 0]);
        assert_eq!(request("PUT", "keyboard/none", &Value::Null)["result"], 0);
        assert_eq!(keyboard(), [0; 3]);
        let single = json!({"id":ids[0], "ids":null});
        let group = json!({"id":null, "ids":ids});
        assert_eq!(request("PUT", "effect", &single)["result"], 0);
        assert_eq!(keyboard(), [0x56, 0x34, 0x12]);
        assert_eq!(
            request("PUT", "effect/remove", &group)["results"],
            json!(vec![json!({"result":0}); 6])
        );
        assert_ne!(request("PUT", "effect", &single)["result"], 0);
        assert_eq!(request("DELETE", "", &Value::Null)["result"], 0);
        assert!(!feed.snapshot().active());
    });
}

#[test]
fn unity_operations_require_registered_classes_and_the_correct_body() {
    let feed = Feed::default();
    let mut client = api::Session::open(
        &feed,
        &json!({"title":"Mouse","category":"game","device_supported":["mouse"]}),
    )
    .unwrap();
    for (path, body) in [
        ("keyboard/static", json!(255)),
        ("mouse/none", json!(0)),
        ("mouse/static", json!({"color":255})),
        ("mouse/static", json!(-1)),
        ("mouse/static", json!({"effects":[255]})),
        ("mouse/custom", json!(vec![0; 30])),
        ("mouse/custom2", json!(vec![vec![0; 7]; 8])),
        ("mouse/custom2/none", Value::Null),
        ("mouse", json!(255)),
        ("effect/remove", json!({"id":null,"ids":null})),
    ] {
        for method in ["POST", "PUT"] {
            assert_ne!(
                client.command(method, &format!("/chromasdk/{path}"), &body)["result"],
                0
            );
        }
    }
    let saved = client.command("POST", "/chromasdk/mouse/static", &json!(255));
    let id = &saved["id"];
    assert_eq!(saved["result"], 0);
    let mut another = api::Session::open(&feed, &registration("Second", "game")).unwrap();
    assert_ne!(
        another.command("PUT", "/chromasdk/effect/remove", &saved)["result"],
        0
    );
    assert_ne!(
        client.command(
            "PUT",
            "/chromasdk/effect/remove",
            &json!({"id":id,"ids":[id]})
        )["result"],
        0
    );
    assert_eq!(
        client.command("PUT", "/chromasdk/effect/remove", &saved)["result"],
        0
    );
    assert!(!feed.snapshot().active());
}

#[test]
fn dotnet_expect_continue_with_no_content_gets_only_a_final_response() {
    with_server(|feed, discovery| {
        let empty = |port, method, path| {
            let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(8)))
                .unwrap();
            // HttpClient sends a zero length on empty PUTs and omits the
            // length entirely for GET and DELETE.
            let length = if method == "PUT" {
                "Content-Length: 0\r\n"
            } else {
                ""
            };
            write!(
                socket,
                "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nExpect: 100-continue\r\n{length}Connection: close\r\n\r\n"
            )
            .unwrap();
            let mut raw = String::new();
            socket.read_to_string(&mut raw).unwrap();
            assert!(raw.starts_with("HTTP/1.1 200"), "{raw}");
            serde_json::from_str::<Value>(raw.split_once("\r\n\r\n").unwrap().1).unwrap()
        };
        let root = "/razer/chromasdk";
        assert_eq!(empty(discovery, "GET", root)["provider"], "UnSynapsed");
        let app = send(discovery, "POST", root, &registration("Test", "game"));
        let port = app["sessionid"].as_u64().unwrap() as u16;
        assert_eq!(empty(port, "PUT", "/chromasdk/heartbeat")["tick"], 1);
        assert_eq!(empty(port, "PUT", "/chromasdk/keyboard/none")["result"], 0);
        assert!(feed.snapshot().active());
        assert_eq!(empty(port, "DELETE", "/chromasdk")["result"], 0);
        assert!(feed.state().clients.is_empty());
    });
}

#[test]
fn bounded_local_clients_can_wait_for_continue_and_reconnect_after_exit() {
    with_server(|feed, port| {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        let root = "/razer/chromasdk";
        let app = registration("Simulated game", "game");
        let body = app.to_string();
        write!(socket,"POST {root} HTTP/1.1\r\nHost: localhost:{port}\r\nExpect: 100-continue\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
        let mut interim = [0u8; 25];
        socket.read_exact(&mut interim).unwrap();
        assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
        assert!(feed.state().clients.is_empty());
        socket.write_all(body.as_bytes()).unwrap();
        let mut raw = String::new();
        socket.read_to_string(&mut raw).unwrap();
        let client: Value = serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap();
        let first = client["sessionid"].as_u64().unwrap() as u16;
        for _ in 1..server::MAX_APPS {
            assert!(send(port, "POST", root, &app)["sessionid"].is_number());
        }
        assert_eq!(send(port, "POST", root, &app)["result"], 8);
        assert_eq!(
            send(first, "DELETE", "/chromasdk", &Value::Null)["result"],
            0
        );
        assert!(send(port, "POST", root, &app)["sessionid"].is_number());
        assert_eq!(feed.state().clients.len(), server::MAX_APPS);
    });
}

#[test]
fn loopback_registration_storage_keyboard_mouse_heartbeat_and_shutdown() {
    exercise_game(|feed, active| assert_eq!(feed.snapshot().active(), active));
}

#[test]
fn games_take_precedence_per_kind_fall_back_and_cannot_revive_after_timeout() {
    let feed = Feed::default();
    let open = |title, category| api::Session::open(&feed, &registration(title, category)).unwrap();
    let mut older = open("A", "game");
    let mut newer = open("B", "game");
    let mut other = open("C", "application");
    let owner = |kind| feed.snapshot().get(kind).map(|p| p.owner);
    for app in [&mut older, &mut newer, &mut other] {
        app.command("PUT", "/chromasdk/keyboard", &color(12));
    }
    other.command("PUT", "/chromasdk/mouse", &color(0xff));
    assert_eq!(owner(Kind::Mouse), Some(other.id));
    assert_eq!(owner(Kind::Keyboard), Some(newer.id));
    older.command("PUT", "/chromasdk/keyboard", &color(15));
    assert_eq!(owner(Kind::Keyboard), Some(newer.id));
    let effect = newer.command("POST", "/chromasdk/headset", &color(1234));
    assert_ne!(
        older.command("PUT", "/chromasdk/effect", &effect)["result"],
        0
    );
    newer.last = Instant::now() - api::EXPIRY;
    assert_ne!(
        newer.command("PUT", "/chromasdk/heartbeat", &Value::Null)["result"],
        0
    );
    assert_ne!(
        newer.command("PUT", "/chromasdk/keyboard", &color(8))["result"],
        0
    );
    assert_eq!(owner(Kind::Keyboard), Some(older.id));
    drop(older);
    assert_eq!(owner(Kind::Keyboard), Some(other.id));
    drop(other);
    assert!(!feed.snapshot().active());
}

#[test]
fn colore_static_numbers_are_checked_before_immediate_and_stored_playback() {
    let feed = Feed::default();
    let mut app = api::Session::open(&feed, &registration("Game", "game")).unwrap();
    for (name, kind) in [
        ("keyboard", Kind::Keyboard),
        ("mouse", Kind::Mouse),
        ("keypad", Kind::Keypad),
        ("headset", Kind::Headset),
        ("mousepad", Kind::Mousepad),
        ("chromalink", Kind::Link),
    ] {
        let path = format!("/chromasdk/{name}");
        let set = "/chromasdk/effect";
        let effect = |p: Value| json!({"effect":"CHROMA_STATIC", "param":p});
        let frame = || feed.snapshot().get(kind).unwrap().frame.zone(0, 0, 1);
        assert_eq!(app.command("PUT", &path, &effect(json!(0)))["result"], 0);
        let saved = app.command("POST", &path, &effect(json!(0x123456)));
        assert_eq!(saved["result"], 0);
        assert_eq!(frame(), [0; 3]);
        assert_eq!(app.command("PUT", set, &saved)["result"], 0);
        assert_eq!(frame(), [0x56, 0x34, 0x12]);
        assert_eq!(app.command("DELETE", set, &saved)["result"], 0);
        for bad in [
            json!(-1),
            json!(0x1000000),
            json!(1.0),
            json!("123"),
            json!({}),
            json!([1]),
        ] {
            let body = effect(bad);
            for method in ["PUT", "POST"] {
                assert_ne!(app.command(method, &path, &body)["result"], 0);
            }
        }
        assert_eq!(frame(), [0x56, 0x34, 0x12]);
    }
}

#[test]
fn kraken_kitty_uses_the_link_canvas_through_its_lighting_interface() {
    use crate::catalog::PRODUCTS;
    let feed = Feed::default();
    let client = |kind| {
        let mut meta = registration("Kitty", "game");
        meta["device_supported"] = json!([kind]);
        api::Session::open(&feed, &meta).unwrap()
    };
    let guid = "/chromasdk/devid=FB357780-4617-43A7-960F-D1190ED54806";
    let kitty = &PRODUCTS[&0x0f19];
    let active = || {
        feed.snapshot()
            .product(kitty)
            .map(|p| p.frame.zone(0, 0, 1))
    };
    let mut headset = client("headset");
    assert_ne!(headset.command("PUT", guid, &color(0xff))["result"], 0);
    assert_eq!(
        headset.command("PUT", "/chromasdk/headset", &color(0xff))["result"],
        0
    );
    assert_eq!(active(), None);
    drop(headset);
    let mut link = client("chromalink");
    let cells = json!({"effect":"CHROMA_CUSTOM", "param":[0x112233,1,2,3,4]});
    assert_eq!(
        link.command("PUT", "/chromasdk/chromalink", &cells)["result"],
        0
    );
    assert_eq!(active(), Some([0x33, 0x22, 0x11]));
    assert_eq!(link.command("PUT", guid, &color(0xff))["result"], 0);
    assert_eq!(active(), Some([255, 0, 0]));
    assert!(feed.snapshot().product(&PRODUCTS[&0x0521]).is_none());
}

#[test]
fn invalid_batches_and_unknown_devices_cannot_change_an_existing_color() {
    let feed = Feed::default();
    let mut info = registration("example", "application");
    info["device_supported"] = json!(["receiver"]);
    assert!(api::Session::open(&feed, &info).is_none());
    let mut app = api::Session::open(&feed, &registration("A", "application")).unwrap();
    let path = "/chromasdk/mouse";
    assert_eq!(app.command("PUT", path, &color(0x0000ff))["result"], 0);
    for invalid in [
        color(0x1000000),
        json!({"effect":"CHROMA_CUSTOM2","param":[[0]]}),
        json!({"effect":"CHROMA_STATIC","param":{"color":-1}}),
        json!({"effect":"any"}),
    ] {
        assert_ne!(app.command("PUT", path, &invalid)["result"], 0);
        assert_ne!(
            app.command("POST", path, &json!({"effects":[color(10),invalid]}))["result"],
            0
        );
    }
    assert_eq!(
        feed.snapshot()
            .get(Kind::Mouse)
            .unwrap()
            .frame
            .zone(4, 0, 1),
        [255, 0, 0]
    );
}

#[test]
fn a_device_guid_does_not_change_siblings_or_override_another_games_class() {
    use crate::catalog::PRODUCTS;
    let feed = Feed::default();
    let mut app = api::Session::open(&feed, &registration("A", "application")).unwrap();
    let path = "/chromasdk/devid=f85e7473-8f03-45b6-a16e-ce26cb8d2441";
    let sent = |pid| {
        feed.snapshot()
            .product(&PRODUCTS[&pid])
            .map(|p| p.frame.zone(0, 0, 1))
    };
    let broad = "/chromasdk/keyboard";
    let id = app.command("POST", path, &color(255));
    assert_eq!(id["result"], 0);
    assert_eq!(app.command("PUT", "/chromasdk/effect", &id)["result"], 0);
    assert_eq!(sent(0x227), Some([255, 0, 0]));
    assert_eq!(sent(0x228), None);
    assert_eq!(sent(0x226), None);
    assert_ne!(
        app.command("PUT", "/chromasdk/devid=0228", &color(1))["result"],
        0
    );
    let mut game = api::Session::open(&feed, &registration("B", "game")).unwrap();
    assert_eq!(game.command("PUT", broad, &color(0xff00))["result"], 0);
    assert_eq!(sent(0x227), Some([0, 255, 0]));
    drop(game);
    assert_eq!(sent(0x227), Some([255, 0, 0]));
    app.command("PUT", broad, &color(1));
    assert_eq!(sent(0x227), Some([1, 0, 0]));
    app.command("PUT", path, &color(2));
    assert_eq!(sent(0x227), Some([2, 0, 0]));
    assert_eq!(sent(0x228), Some([1, 0, 0]));
    assert_eq!(sent(0x517), None);
}

#[test]
fn clients_cannot_choose_a_usb_target_or_activate_a_remote_command() {
    let feed = Feed::default();
    let mut client = api::Session::open(
        &feed,
        &json!({"title":"Example","category":"game","device_supported":["mouse"]}),
    )
    .unwrap();
    for name in [
        "keyboard",
        "0055",
        "profile",
        "device",
        "command",
        "brightness",
    ] {
        assert_ne!(
            client.command(
                "PUT",
                &format!("/chromasdk/{name}"),
                &json!({"effect":"CHROMA_NONE"})
            )["result"],
            0
        );
        assert!(!feed.snapshot().active());
    }
}

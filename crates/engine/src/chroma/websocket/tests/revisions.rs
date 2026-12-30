//! Exercise the same synthetic data over each wire operation. The REST
//! helper checks HTTP status independently of the application result.
use super::*;
use crate::chroma::{Inventory, Policy, Rules, testing::color};

const KEYS: &str = "F85E7473-8F03-45B6-A16E-CE26CB8D2441";
const ELITE: &str = "77834867-3237-4A9F-AD77-4A46C4183003";
const EFFECT: &str = "/chromasdk/effect";

enum Client {
    Direct(u16),
    Stored(u16),
    Socket(Box<Socket>),
}

impl Client {
    async fn draw(&mut self, target: &str, mut body: Value) -> i64 {
        let rest = || {
            if target.len() == 36 {
                format!("/chromasdk/devid={target}")
            } else {
                format!("/chromasdk/{target}")
            }
        };
        let reply = match self {
            Self::Socket(ws) => {
                body["endpoint"] = json!(target);
                return send(ws, body).await;
            }
            Self::Direct(port) => testing::send(*port, "PUT", &rest(), &body),
            Self::Stored(port) => {
                let stored = testing::send(*port, "POST", &rest(), &body);
                if stored["result"] != 0 {
                    assert!(stored.get("id").is_none());
                    stored
                } else {
                    let id = json!({"id":stored["id"]});
                    let applied = testing::send(*port, "PUT", EFFECT, &id);
                    assert_eq!(testing::send(*port, "DELETE", EFFECT, &id)["result"], 0);
                    assert_eq!(testing::send(*port, "PUT", EFFECT, &id)["result"], 1168);
                    applied
                }
            }
        };
        reply["result"].as_i64().unwrap()
    }
}

async fn exercise(feed: &Feed, client: &mut Client) {
    // The two keyboard formats use different background dimensions
    // and exactly the same key plane. W overrides include explicit black.
    let key = |model, id| {
        let map = crate::studio::layout::find(0x0227, 1).unwrap();
        let (i, cell) = map
            .cells
            .iter()
            .enumerate()
            .find(|(_, cell)| cell.id == id)
            .unwrap();
        feed.snapshot()
            .product(&PRODUCTS[&model])
            .map(|p| p.frame.cell(map, cell, i))
    };
    for (op, rows, cols, mask, expected) in [
        ("CHROMA_CUSTOM_KEY", 6, 22, 0x01123456, [0x56, 0x34, 0x12]),
        ("CHROMA_CUSTOM2", 8, 24, 0x01000000, [0, 0, 0]),
    ] {
        let mut param = json!({"color":vec![vec![0x030201;cols];rows],"key":vec![vec![0;22];6]});
        param["key"][2][3] = json!(mask);
        let draw = |p: &Value| json!({"effect":op,"param":p});
        assert_eq!(client.draw("keyboard", draw(&param)).await, 0);
        assert_eq!(key(0x0227, 0x202), Some(expected));
        assert_eq!(key(0x0227, 0x302), Some([1, 2, 3]));
        param["key"][5][21] = json!(0x02000000);
        assert_eq!(client.draw("keyboard", draw(&param)).await, 87);
        assert_eq!(key(0x0227, 0x202), Some(expected));
    }
    assert_eq!(client.draw(KEYS, color(0x123456)).await, 0);
    assert_eq!(key(0x0227, 0x202), Some([0x56, 0x34, 0x12]));
    assert_eq!(key(0x0203, 0x202), Some([0; 3]));
    for (target, invalid) in [
        (
            "keyboard",
            json!({"effect":"CHROMA_REACTIVE","param":{"color":55}}),
        ),
        (
            "keyboard",
            json!({"effect":"CHROMA_CUSTOM2","param":vec![vec![0;24];8]}),
        ),
        ("headset", color(1)),
        ("CD1E09A5-D5E6-4A6C-A93B-E6D9BF1D2092", color(1)),
        (
            "mouse",
            json!({"effect":"CHROMA_STATIC","param":{"ledId":1,"color":5}}),
        ),
    ] {
        assert_eq!(client.draw(target, invalid).await, 87);
        assert_eq!(key(0x0227, 0x202), Some([0x56, 0x34, 0x12]));
        assert!(feed.snapshot().get(Kind::Headset).is_none());
    }
    let wheel = || json!({"effect":"USC_MOUSE_LED","param":{"led":1,"value":color(0x0000ff)}});
    assert_eq!(client.draw("mouse", wheel()).await, 50);
    assert!(feed.snapshot().get(Kind::Mouse).is_none());
    assert_eq!(client.draw("mouse", color(0xff0000)).await, 0);
    assert_eq!(client.draw(ELITE, color(0x00ff00)).await, 0);
    assert_eq!(client.draw("mouse", wheel()).await, 0);
    let pair = |model| {
        let snap = feed.snapshot();
        let f = &snap.product(&PRODUCTS[&model]).unwrap().frame;
        [f.zone(1, 0, 2), f.zone(4, 1, 2)]
    };
    assert_eq!(pair(0x005c), [[255, 0, 0], [0, 255, 0]]);
    assert_eq!(pair(0x0043), [[255, 0, 0], [0, 0, 255]]);
    // Pausing a class removes only its publications from the current
    // composition. No powered device or hardware identity is assumed.
    let policy = Policy {
        excluded: Kind::Keyboard.bit(),
        ..Default::default()
    };
    feed.configure(
        testing::selector_inventory(),
        &Rules::from([("Matrix".into(), policy)]),
    );
    assert_eq!(client.draw("keyboard", color(7)).await, 0);
    assert_eq!(key(0x0227, 0x202), None);
    assert_eq!(pair(0x005c), [[255, 0, 0], [0, 255, 0]]);
    feed.configure(testing::selector_inventory(), &Rules::new());
    assert_eq!(key(0x0227, 0x202), Some([7, 0, 0]));
}

#[test]
fn rest_v4_direct_and_stored_and_websocket_v4_direct_are_consistent() {
    for transport in ["REST direct", "REST stored", "WebSocket"] {
        testing::with_servers(|feed, port, wsport| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let run = async {
                let mut reg = testing::registration("Matrix", "game");
                reg["device_supported"] = json!(["keyboard", "mouse"]);
                let mut client = if transport == "WebSocket" {
                    let mut socket = open(wsport).await;
                    assert_eq!(send(&mut socket, reg).await, 0);
                    assert_eq!(
                        send(&mut socket, json!({"endpoint":"effect","id":KEYS})).await,
                        87
                    );
                    Client::Socket(Box::new(socket))
                } else {
                    let id = testing::send(port, "POST", ROOT, &reg)["sessionid"]
                        .as_u64()
                        .unwrap() as u16;
                    if transport == "REST direct" {
                        Client::Direct(id)
                    } else {
                        Client::Stored(id)
                    }
                };
                feed.configure(testing::selector_inventory(), &Rules::new());
                exercise(feed, &mut client).await;
                match client {
                    Client::Socket(mut ws) => Socket::close(&mut ws, None).await.unwrap(),
                    Client::Direct(id) | Client::Stored(id) => {
                        let path = format!("/chromasdk/devid={KEYS}");
                        let query = || testing::send(id, "GET", &path, &Value::Null);
                        assert_eq!(query(), json!({"result":0,"type":1,"connected":2}));
                        feed.configure(Inventory::default(), &Rules::new());
                        assert_eq!(query(), json!({"result":0,"type":1,"connected":0}));
                        let status = testing::send(id, "GET", "/chromasdk/status", &Value::Null);
                        assert_eq!(status["connected_mask"], 0);
                        assert_eq!(status["access"], false);
                        assert_eq!(
                            testing::send(id, "DELETE", "/chromasdk", &Value::Null)["result"],
                            0
                        );
                    }
                }
            };
            rt.block_on(async { timeout(Duration::from_secs(12), run).await.unwrap() });
        });
    }
}

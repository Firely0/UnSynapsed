//! A loopback client and server for the tests here and in the crates above.
use super::*;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpStream,
    time::Duration,
};

pub fn registration(title: &str, category: &str) -> Value {
    json!({"title":title,"category":category,"device_supported":["keyboard","mouse","headset","keypad","mousepad","chromalink"]})
}

pub(super) fn color(rgb: u32) -> Value {
    json!({"effect":"CHROMA_STATIC","param":{"color":rgb}})
}

// Two keyboards and one of each other canvas, plus two Blades and two
// speakers split across their ordinary and Chroma Link canvases.
#[cfg(test)]
pub(super) fn selector_inventory() -> Inventory {
    let mut inventory = Inventory::default();
    for pid in [
        0x0227, 0x0227, 0x0043, 0x0504, 0x0c00, 0x0208, 0x0f09, 0x020f, 0x023b, 0x0517, 0x0532,
    ] {
        inventory.add_model(&crate::catalog::PRODUCTS[&pid]);
    }
    inventory
}

pub fn send(port: u16, method: &str, path: &str, data: &Value) -> Value {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    let body = if data.is_null() {
        String::new()
    } else {
        data.to_string()
    };
    write!(socket,"{method} {path} HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
    let mut raw = String::new();
    socket.read_to_string(&mut raw).unwrap();
    let (header, result) = raw.split_once("\r\n\r\n").unwrap();
    assert!(header.starts_with("HTTP/1.1 200"), "{header}");
    assert!(!header.contains("Access-Control-Allow-Origin"));
    serde_json::from_str(result).unwrap()
}

pub fn with_server(f: impl FnOnce(&Feed, u16)) {
    with_servers(|feed, http, _| f(feed, http));
}

/// One cooperating registration, with no input or lighting approval.
pub fn with_reactive_client(pid: u16, f: impl FnOnce(&Feed, u16, u64)) {
    with_server(|feed, discovery| {
        let mut devices = Inventory::default();
        devices.add(&crate::catalog::PRODUCTS[&pid]);
        feed.configure(devices, &Rules::new());
        let mut info = registration("Local example", "game");
        info["unsynapsed_reactive"] = json!(1);
        let joined = send(discovery, "POST", "/razer/chromasdk", &info);
        assert_eq!(joined["unsynapsed_reactive"], 1);
        let port = joined["sessionid"].as_u64().unwrap() as u16;
        let session = feed.applications()[0].session;
        f(feed, port, session);
    })
}

pub fn with_servers(f: impl FnOnce(&Feed, u16, u16)) {
    let feed = Feed::default();
    let server_feed = feed.clone();
    let (stop, cancel) = oneshot::channel();
    let (ready, port) = std::sync::mpsc::channel();
    let task = std::thread::spawn(move || server::test_server(server_feed, ready, cancel));
    let discovery = port.recv_timeout(Duration::from_secs(8)).unwrap();
    assert!(feed.generation().is_some() && feed.ports().websocket);
    f(&feed, discovery.0, discovery.1);
    stop.send(()).unwrap();
    task.join().unwrap();
    assert!(!feed.snapshot().active());
}

// Exercise real, ephemeral loopback sockets. No discovery port reservation,
// foreground window, hardware or synthesized keyboard/mouse input needed.
pub fn exercise_game(mut check: impl FnMut(&Feed, bool)) {
    with_server(|feed, discovery| {
        let root = "/razer/chromasdk";
        let info = send(discovery, "GET", root, &Value::Null);
        assert_eq!(info["provider"], "UnSynapsed");
        for key in ["core", "device", "version"] {
            assert_eq!(info[key], "4.0.0");
        }
        for port in [54235, 13337] {
            assert!(super::reserves(port, false) && super::reserves(port, true));
        }
        for port in [54236, 13339] {
            assert!(!super::reserves(port, false) && super::reserves(port, true));
        }
        check(feed, false);
        let client = send(discovery, "POST", root, &registration("Strategy", "game"));
        let port = client["sessionid"].as_u64().unwrap() as u16;
        assert_ne!(port, discovery);
        assert_eq!(client["uri"], format!("http://127.0.0.1:{port}/chromasdk"));
        let request = |method, suffix: &str, data: &Value| {
            send(port, method, &format!("/chromasdk{suffix}"), data)
        };
        check(feed, false);
        let group = request(
            "POST",
            "/keyboard",
            &json!({"effects":[color(0x123456),color(0x654321)]}),
        );
        let first = group["results"][0]["id"].as_str().unwrap();
        let second = group["results"][1]["id"].as_str().unwrap();
        assert_ne!(first, second);
        check(feed, false);
        assert_eq!(request("PUT", "/effect", &json!({"id":first}))["result"], 0);
        assert_eq!(
            feed.snapshot()
                .get(Kind::Keyboard)
                .unwrap()
                .frame
                .zone(1, 0, 1),
            [0x56, 0x34, 0x12]
        );
        check(feed, true);
        assert_eq!(request("PUT", "/heartbeat", &Value::Null)["tick"], 1);
        assert_eq!(
            request("PUT", "/effect", &json!({"ids":[first,second]}))["results"],
            json!([{"result":0},{"result":0}])
        );
        let mut keys = [[0u32; 22]; 6];
        for (row, col) in [(4, 1), (4, 14), (5, 1), (5, 14)] {
            keys[row][col] = 0x100ff00;
        }
        let background = [[0u32; 22]; 6];
        let lit = json!({"effect":"CHROMA_CUSTOM_KEY","param":{"color":background,"key":keys}});
        assert_eq!(request("PUT", "/keyboard", &lit)["result"], 0);
        assert_eq!(request("PUT", "/mouse", &color(0xff00))["result"], 0);
        check(feed, true);
        assert_eq!(
            request("DELETE", "/effect", &json!({"ids":[first,second]}))["results"][1]["result"],
            0
        );
        assert_ne!(request("PUT", "/effect", &json!({"id":first}))["result"], 0);
        check(feed, true);
        assert_eq!(request("DELETE", "", &Value::Null)["result"], 0);
        check(feed, false);
    });
}

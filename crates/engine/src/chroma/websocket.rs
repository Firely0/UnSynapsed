//! Razer's WebSocket v4 messages use «endpoint» in the JSON object.
//! <https://assets.razerzone.com/dev_portal/websocket/html/pages.html>
//! Initialization, grants, validation and teardown are shared with REST.
use super::{
    Feed,
    api::{EXPIRY, Session},
    http::{self, IO_LIMIT},
    server::{MAX_APPS, ROOT},
    transport::Stream,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::time::timeout;
use tokio_tungstenite::{
    accept_hdr_async_with_config,
    tungstenite::{
        Message,
        handshake::server::Request,
        http::{Response, Uri},
        protocol::WebSocketConfig,
    },
};

fn permitted(request: &Request, port: u16, allowed_origin: Option<&str>) -> bool {
    let headers = request.headers();
    if request.uri().scheme().is_some()
        || request.uri().authority().is_some()
        || request.uri().path().trim_end_matches('/') != ROOT
        || request.uri().query().is_some()
        || headers.get_all("host").iter().count() != 1
        || !headers
            .get("host")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| http::local_host(v, port))
        || [
            "transfer-encoding",
            "content-length",
            "authorization",
            "cookie",
            "referer",
        ]
        .iter()
        .any(|k| headers.contains_key(*k))
    {
        return false;
    }
    if headers.contains_key("origin") {
        return headers.get_all("origin").iter().count() == 1
            && allowed_origin
                .is_some_and(|expected| headers["origin"].as_bytes() == expected.as_bytes());
    }
    !headers.keys().any(|k| k.as_str().starts_with("sec-fetch-"))
}

// A web application is an explicit additional opt-in, only over TLS. Match
// one complete https origin. No wildcard, "null", URL, credentials or path.
pub(super) fn website(origin: &str) -> Option<&str> {
    let host = origin.strip_prefix("https://")?;
    let parsed: Uri = origin.parse().ok()?;
    (parsed.authority()?.as_str() == host
        && !host.contains('@')
        && !host.contains('*')
        && !parsed.host()?.is_empty())
    .then_some(origin)
}

fn command(session: &mut Session, data: &Value) -> Value {
    let Some(endpoint) = data["endpoint"].as_str() else {
        return json!({"result":87});
    };
    // The socket accepts lighting frames, never arbitrary REST operations
    // or paths. Effect IDs cannot be transferred between clients.
    let path = if super::Kind::parse(endpoint).is_some() {
        format!("/chromasdk/{endpoint}")
    } else {
        // WebSocket v4 uses a bare GUID for device models and "devid="
        // for the virtual Desktop. Both go through the same catalog and
        // registration checks in address::Endpoint as REST frames do.
        // https://assets.razerzone.com/dev_portal/websocket/html/md__websocket_external_09_device_specific.html
        // https://assets.razerzone.com/dev_portal/websocket/html/md__websocket_external_03_desktop.html
        let id = endpoint.strip_prefix("devid=").unwrap_or(endpoint);
        if id.len() != 36 || id.contains('/') {
            return json!({"result":87});
        }
        format!("/chromasdk/devid={id}")
    };
    session.command("PUT", &path, data)
}

pub(super) async fn handle(
    stream: impl Stream,
    port: u16,
    feed: Feed,
    origin: Option<&str>,
) -> anyhow::Result<()> {
    let config = WebSocketConfig::default()
        .read_buffer_size(8192)
        .write_buffer_size(0)
        .max_write_buffer_size(16384)
        .max_frame_size(Some(http::BODY_LIMIT))
        .max_message_size(Some(http::BODY_LIMIT));
    // Tungstenite's handshake callback requires its HTTP response by value.
    #[allow(clippy::result_large_err)]
    let handshake = accept_hdr_async_with_config(
        stream,
        |req: &Request, reply| {
            if permitted(req, port, origin) {
                Ok(reply)
            } else {
                Err(Response::builder().status(403).body(None).unwrap())
            }
        },
        Some(config),
    );
    let mut ws = timeout(IO_LIMIT, handshake).await??;
    let mut session: Option<Session> = None;
    let mut ping = false;
    loop {
        // A static color remains live while the peer is alive. Unlike REST,
        // the WebSocket protocol does not require a JSON heartbeat.
        let wait = if session.is_none() || ping {
            IO_LIMIT
        } else {
            EXPIRY - Duration::from_secs(5)
        };
        let message = match timeout(wait, ws.next()).await {
            Ok(Some(msg)) => msg?,
            Ok(None) => break,
            Err(_) if session.is_some() && !ping => {
                timeout(IO_LIMIT, ws.send(Message::Ping(Default::default()))).await??;
                ping = true;
                continue;
            }
            Err(_) => break,
        };
        if let Some(s) = session.as_mut() {
            if s.expired(Instant::now()) {
                break;
            }
            s.last = Instant::now();
        }
        ping = false;
        let data = match message {
            Message::Close(_) => {
                let _ = timeout(IO_LIMIT, ws.flush()).await;
                break;
            }
            Message::Ping(_) | Message::Pong(_) if session.is_some() => {
                timeout(IO_LIMIT, ws.flush()).await??;
                continue;
            }
            Message::Text(text) => serde_json::from_str::<Value>(&text).ok(),
            _ => None,
        };
        let reply = if let Some(s) = session.as_mut() {
            data.as_ref()
                .map_or_else(|| json!({"result":87}), |d| command(s, d))
        } else if feed.state().clients.len() >= MAX_APPS {
            json!({"result":8})
        } else {
            session = data.as_ref().and_then(|d| Session::open(&feed, d));
            json!({"result":if session.is_some(){0}else{87}})
        };
        let close = session.is_none() || data.is_none();
        // A slow peer must not pin a decoded color plane while we wait.
        drop(data);
        timeout(IO_LIMIT, ws.send(Message::text(reply.to_string()))).await??;
        if close {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    mod revisions;

    use super::*;
    use crate::{
        catalog::PRODUCTS,
        chroma::{Kind, testing},
    };
    type Socket = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;
    async fn open(port: u16) -> Socket {
        let socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        tokio_tungstenite::client_async(format!("ws://127.0.0.1:{port}{ROOT}"), socket)
            .await
            .unwrap()
            .0
    }
    async fn send(ws: &mut Socket, value: Value) -> i64 {
        ws.send(Message::text(value.to_string())).await.unwrap();
        let reply = ws.next().await.unwrap().unwrap();
        serde_json::from_str::<Value>(reply.to_text().unwrap()).unwrap()["result"]
            .as_i64()
            .unwrap()
    }
    #[test]
    fn websocket_uses_real_frames_grants_limits_and_disconnect_cleanup_with_rest() {
        testing::with_servers(|feed, port, wsport| {
            let ctl = testing::send(
                port,
                "POST",
                ROOT,
                &testing::registration("Base", "application"),
            );
            let rest = ctl["sessionid"].as_u64().unwrap() as u16;
            assert_eq!(
                testing::send(rest, "PUT", "/chromasdk/keyboard", &testing::color(7))["result"],
                0
            );
            let owner = || feed.snapshot().get(Kind::Keyboard).unwrap().owner;
            let base = owner();
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let scenario = async {
                let color = |kind| json!({"endpoint":kind, "effect":"CHROMA_STATIC", "param":{"color":258}});
                let mut first = open(wsport).await;
                assert_eq!(send(&mut first, color("keyboard")).await, 87);

                let mut s = open(wsport).await;
                let mut game = testing::registration("A", "game");
                game["device_supported"] = json!(["keyboard"]);
                assert_eq!(send(&mut s, game).await, 0);
                assert_eq!(owner(), base);
                for invalid in [
                    "mouse",
                    "keyboard/custom",
                    "heartbeat",
                    "profile",
                    "devid=wrong",
                    "event",
                    "AEC50D91-B1F1-452F-8E16-7B73F376FDF3", // Unregistered mouse.
                    "00000000-0000-0000-0000-000000000000",
                    "{2ea1bb63-ca28-428d-9f06-196b88330bbb}",
                    "2ea1bb63-ca28-428d-9f06-196b88330bbb/static",
                ] {
                    assert_eq!(send(&mut s, color(invalid)).await, 87, "{invalid}");
                }
                assert_eq!(owner(), base);

                let model = "2ea1bb63-ca28-428d-9f06-196b88330bbb";
                let pixel = |pid| {
                    feed.snapshot()
                        .product(&PRODUCTS[&pid])
                        .map(|p| p.frame.zone(0, 0, 1))
                };
                assert_eq!(send(&mut s, color(model)).await, 0);
                assert_eq!(pixel(0x0203), Some([2, 1, 0]));
                assert_eq!(pixel(0x0227), Some([7, 0, 0])); // Still belongs to the REST client.
                assert_eq!(owner(), base);

                let custom = json!({
                    "endpoint":format!("devid={}", model.to_ascii_uppercase()),
                    "effect":"CHROMA_CUSTOM", "param":vec![vec![9;22];6]
                });
                assert_eq!(send(&mut s, custom).await, 0);
                assert_eq!(pixel(0x0203), Some([9, 0, 0]));
                let desktop = json!({
                    "endpoint":"devid=EB96AB11-E327-4BC0-B3E3-862BBB963B5D",
                    "effect":"CHROMA_CUSTOM","param": vec![vec![0x563412;37];19]
                });
                assert_eq!(send(&mut s, desktop).await, 0);
                for pid in [0x0203, 0x0227] {
                    assert_eq!(pixel(pid), Some([0x12, 0x34, 0x56]));
                }
                assert_eq!(pixel(0x0043), None);

                let extended = json!({
                    "endpoint":"keyboard", "effect":"CHROMA_CUSTOM",
                    "param":vec![vec![0x123456;24];8], "token":1_700_000_000_000_u64
                });
                assert_eq!(send(&mut s, extended).await, 0);
                assert_eq!(pixel(0x0227), Some([0x56, 0x34, 0x12]));
                assert_eq!(send(&mut s, color("keyboard")).await, 0);
                assert_ne!(owner(), base);
                let clear = json!({"endpoint":"keyboard","effect":"CHROMA_NONE"});
                assert_eq!(send(&mut s, clear).await, 0);
                s.close(None).await.unwrap();
                while owner() != base {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            rt.block_on(async { timeout(Duration::from_secs(10), scenario).await.unwrap() });
            assert_eq!(feed.applications().len(), 1);
            testing::send(rest, "DELETE", "/chromasdk", &Value::Null);
            assert!(!feed.snapshot().active());
        });
    }

    #[test]
    fn websocket_v4_accepts_published_class_layouts() {
        let feed = Feed::default();
        let info = testing::registration("WebSocket", "game");
        let mut session = Session::open(&feed, &info).unwrap();
        let keys = vec![vec![0; 22]; 6];
        let color = 0x563412;
        for (endpoint, kind, effect, param) in [
            (
                "keyboard",
                Kind::Keyboard,
                "CHROMA_CUSTOM",
                json!(vec![vec![color; 22]; 6]),
            ),
            (
                "keyboard",
                Kind::Keyboard,
                "CHROMA_CUSTOM_KEY",
                json!({"color":vec![vec![color;22];6],"key":keys}),
            ),
            (
                "keyboard",
                Kind::Keyboard,
                "CHROMA_CUSTOM2",
                json!({"color":vec![vec![color;24];8],"key":keys}),
            ),
            (
                "keypad",
                Kind::Keypad,
                "CHROMA_CUSTOM",
                json!(vec![vec![color; 5]; 4]),
            ),
            (
                "mouse",
                Kind::Mouse,
                "CHROMA_CUSTOM2",
                json!(vec![vec![color; 7]; 9]),
            ),
            (
                "mousepad",
                Kind::Mousepad,
                "CHROMA_CUSTOM",
                json!(vec![color; 20]),
            ),
            (
                "headset",
                Kind::Headset,
                "CHROMA_CUSTOM",
                json!(vec![color; 5]),
            ),
            (
                "chromalink",
                Kind::Link,
                "CHROMA_CUSTOM",
                json!(vec![color; 5]),
            ),
        ] {
            let draw = json!({"endpoint":endpoint, "effect":effect, "param":param});
            assert_eq!(
                command(&mut session, &draw),
                json!({"result":0}),
                "{endpoint} {effect}"
            );
            let current = feed.snapshot();
            let frame = &current.get(kind).unwrap().frame;
            assert_eq!(
                frame.zone(0, 0, 1),
                [0x12, 0x34, 0x56],
                "{endpoint} {effect}"
            );
        }
        // Clear the HDK alone. Other accessories retain the class effect.
        let hdk =
            json!({"endpoint":"BB2E9C9B-B0D2-461A-BA52-230B5D6C3609", "effect":"CHROMA_NONE"});
        assert_eq!(command(&mut session, &hdk), json!({"result":0}));
        let current = feed.snapshot();
        let pixel = |pid| {
            current
                .product(&PRODUCTS[&pid])
                .unwrap()
                .frame
                .zone(0, 0, 1)
        };
        assert_eq!(pixel(0x0f09), [0; 3]);
        assert_eq!(pixel(0x0215), [0x12, 0x34, 0x56]);
    }

    #[test]
    fn web_origin_permissions_are_exact_and_strictly_opt_in() {
        for invalid in [
            "null",
            "*",
            "http://localhost",
            "https://f.invalid/path",
            "https://*.invalid",
            "https://a@b.invalid",
            "https://f.invalid?url",
        ] {
            assert!(website(invalid).is_none(), "{invalid}");
        }
        let trusted = website("https://client.invalid:9443").unwrap();
        let request = |origin: &str, host: &str| {
            Request::builder()
                .uri(ROOT)
                .header("Host", host)
                .header("Origin", origin)
                .body(())
                .unwrap()
        };
        let local = "localhost:13339";
        let good = request(trusted, local);
        assert!(!permitted(&good, 13339, None));
        assert!(permitted(&good, 13339, Some(trusted)));
        for q in [
            request("https://client.invalid", local),
            request("https://client.invalid.example:9443", local),
            request(trusted, "localhost.example:13339"),
        ] {
            assert!(!permitted(&q, 13339, Some(trusted)));
        }
    }
}

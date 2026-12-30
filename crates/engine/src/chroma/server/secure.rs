//! Use a temporary localhost certificate in CI, trusted only by this client.
//! Every listener uses a random loopback port. No DNS or trust-store changes.
use super::*;
use crate::chroma::{
    Kind,
    testing::{color, registration},
};
use std::{
    io::{Read, Write},
    net::TcpStream as Socket,
    path::PathBuf,
    time::Duration,
};
use tokio_rustls::rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    crypto::ring,
    pki_types::{CertificateDer, pem::PemObject},
};
use tokio_tungstenite::tungstenite::{self as ws, client::IntoClientRequest};
const ORIGIN: &str = "https://lighting.example.test";

fn client(dir: &std::path::Path) -> Arc<ClientConfig> {
    let leaf = CertificateDer::from_pem_file(dir.join("cert.pem")).unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(leaf).unwrap();
    #[expect(deprecated, reason = "match the local SDK TLS provider")]
    let backend = ring::default_provider();
    Arc::new(
        ClientConfig::builder_with_provider(Arc::new(backend))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

type Stream = StreamOwned<ClientConnection, Socket>;
fn connect(config: &Arc<ClientConfig>, port: u16) -> Stream {
    let tcp = Socket::connect(("127.0.0.1", port)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
    let connection =
        ClientConnection::new(config.clone(), "localhost".try_into().unwrap()).unwrap();
    Stream::new(connection, tcp)
}

fn send(mut stream: Stream, port: u16, method: &str, path: &str, value: Value) -> Value {
    let body = if value.is_null() {
        String::new()
    } else {
        value.to_string()
    };
    write!(stream,"{method} {path} HTTP/1.1\r\nHost: localhost:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    stream.flush().unwrap();
    let mut result = String::new();
    stream.read_to_string(&mut result).unwrap();
    serde_json::from_str(result.split_once("\r\n\r\n").unwrap().1).unwrap()
}

fn web(mut stream: Stream, port: u16, method: &str, path: &str, body: Value) -> String {
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let headers = if method == "OPTIONS" {
        "Access-Control-Request-Method: POST\r\nAccess-Control-Request-Headers: content-type"
    } else {
        "Content-Type: application/json"
    };
    write!(stream,"{method} {path} HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: {ORIGIN}\r\nSec-Fetch-Site: cross-site\r\nReferer: {ORIGIN}/\r\n{headers}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    stream.flush().unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    reply
}

#[test]
#[ignore = "requires an ephemeral localhost certificate from the native checks"]
fn secure_game_lighting_with_an_explicit_browser_origin() {
    let dir = PathBuf::from(std::env::var_os("UNSYNAPSED_TEST_CHROMA_TLS_DIR").unwrap());
    let tls = Transport::local(&dir).unwrap();
    let config = client(&dir);
    let host = Feed::default();
    host.configure(
        crate::chroma::testing::selector_inventory(),
        &Default::default(),
    );
    let feed = host.clone();
    let (stop, cancel) = oneshot::channel();
    let (ready, rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        LocalSet::new().block_on(&runtime, async {
            let plain = Listener::bind(0).unwrap();
            let ws = Listener::bind(0).unwrap();
            let https = Listener::bind(0).unwrap();
            let wss = Listener::bind(0).unwrap();
            let ports = (https.port, wss.port, ws.port);
            let extras = Extras {
                ws: Some(ws),
                wss: Some(wss),
                https: Some(https),
                transport: tls,
                origin: Some(Arc::from(ORIGIN)),
                tls_requested: true,
            };
            listen(plain, extras, feed, cancel, || ready.send(ports).unwrap())
                .await
                .unwrap();
        });
    });
    let (https, wss, native) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(host.generation().is_some() && host.ports().browser);
    let mut registration = registration("TLS client", "game");
    registration["unsynapsed_haptics"] = 1.into();
    registration["unsynapsed_reactive"] = 1.into();
    let allowed = format!("Access-Control-Allow-Origin: {ORIGIN}\r\n");
    let preflight = web(connect(&config, https), https, "OPTIONS", ROOT, Value::Null);
    assert!(preflight.contains(&allowed));
    assert!(host.applications().is_empty());
    let on_web = web(
        connect(&config, https),
        https,
        "POST",
        ROOT,
        registration.clone(),
    );
    assert!(on_web.contains(&allowed));
    let reply: Value = serde_json::from_str(on_web.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert!(reply.get("unsynapsed_haptics").is_none());
    assert!(reply.get("unsynapsed_reactive").is_none());
    assert!(!host.applications()[0].haptic_source);
    assert!(!host.applications()[0].reactive_source);
    let web_port = u16::try_from(reply["sessionid"].as_u64().unwrap()).unwrap();
    // A native client cannot change a browser-owned session, and even an
    // authorized website cannot query which devices the user has connected.
    let rejected = send(
        connect(&config, web_port),
        web_port,
        "DELETE",
        "/chromasdk",
        Value::Null,
    );
    assert_eq!(rejected, json!({"result":87}));
    for path in [
        "/chromasdk/status",
        "/chromasdk/devid=EB96AB11-E327-4BC0-B3E3-862BBB963B5D",
    ] {
        let denied = web(
            connect(&config, web_port),
            web_port,
            "GET",
            path,
            Value::Null,
        );
        assert!(denied.contains(&allowed));
        let result: Value = serde_json::from_str(denied.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(result, json!({"result":87}));
    }
    let paint = web(
        connect(&config, web_port),
        web_port,
        "PUT",
        "/chromasdk/keyboard",
        color(0x20100),
    );
    assert!(paint.contains(&allowed));
    assert!(host.snapshot().get(Kind::Keyboard).is_some());
    let goodbye = web(
        connect(&config, web_port),
        web_port,
        "DELETE",
        "/chromasdk",
        Value::Null,
    );
    assert!(goodbye.contains(&allowed));
    assert!(host.applications().is_empty());
    let reply = send(
        connect(&config, https),
        https,
        "POST",
        ROOT,
        registration.clone(),
    );
    let port = u16::try_from(reply["sessionid"].as_u64().unwrap()).unwrap();
    assert_eq!(reply["unsynapsed_haptics"], 1);
    assert_eq!(reply["unsynapsed_reactive"], 1);
    assert!(host.applications()[0].haptic_source);
    assert!(host.applications()[0].reactive_source);
    assert_eq!(reply["uri"], format!("https://localhost:{port}/chromasdk"));
    let status = send(
        connect(&config, port),
        port,
        "GET",
        "/chromasdk/status",
        Value::Null,
    );
    assert_eq!(status["count_system"], 2);
    assert_eq!(status["count_speaker"], 2);
    let denied = web(
        connect(&config, port),
        port,
        "PUT",
        "/chromasdk/mouse",
        color(255),
    );
    assert!(denied.starts_with("HTTP/1.1 400") && !denied.contains(&allowed));
    assert!(!host.snapshot().active());
    assert_eq!(
        send(
            connect(&config, port),
            port,
            "PUT",
            "/chromasdk/mouse",
            color(0x30201)
        )["result"],
        0
    );
    assert_eq!(
        host.snapshot()
            .get(Kind::Mouse)
            .unwrap()
            .frame
            .zone(0, 0, 1),
        [1, 2, 3]
    );
    assert_eq!(
        send(
            connect(&config, port),
            port,
            "DELETE",
            "/chromasdk",
            Value::Null
        )["result"],
        0
    );
    let open = |origin: &'static str| {
        let mut req = format!("wss://localhost:{wss}{ROOT}")
            .into_client_request()
            .unwrap();
        req.headers_mut().insert("origin", origin.parse().unwrap());
        ws::client(req, connect(&config, wss)).map_err(Box::new)
    };
    assert!(open("https://other.example.test").is_err());
    let (mut client, _) = open(ORIGIN).unwrap();
    let ports = host.ports();
    assert!(ports.https && ports.wss && ports.websocket && ports.browser);
    let local = || {
        let stream = Socket::connect(("127.0.0.1", native)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
    };
    let url = format!("ws://127.0.0.1:{native}{ROOT}");
    let mut browser = url.as_str().into_client_request().unwrap();
    browser
        .headers_mut()
        .insert("origin", ORIGIN.parse().unwrap());
    assert!(ws::client(browser, local()).is_err());
    let (mut game, _) = ws::client(url.as_str(), local()).unwrap();
    let mut native_registration = crate::chroma::testing::registration("Native client", "game");
    native_registration["unsynapsed_haptics"] = 1.into();
    native_registration["unsynapsed_reactive"] = 1.into();
    game.send(ws::Message::text(native_registration.to_string()))
        .unwrap();
    assert_eq!(game.read().unwrap().to_text().unwrap(), r#"{"result":0}"#);
    assert!(
        host.applications()
            .iter()
            .any(|app| app.title == "Native client" && !app.haptic_source && !app.reactive_source)
    );
    for command in [
        registration,
        json!({"endpoint":"chromalink","effect":"CHROMA_STATIC","param":{"color":255}}),
    ] {
        client.send(ws::Message::text(command.to_string())).unwrap();
        assert_eq!(client.read().unwrap().to_text().unwrap(), r#"{"result":0}"#);
    }
    assert_eq!(
        host.snapshot().get(Kind::Link).unwrap().frame.zone(0, 0, 1),
        [255, 0, 0]
    );
    assert!(host.applications().iter().all(|app| !app.reactive_source));
    assert!(
        host.applications()
            .iter()
            .any(|app| app.title == "Native client")
    );
    game.close(None).unwrap();
    client.close(None).unwrap();
    drop(client);
    stop.send(()).unwrap();
    server.join().unwrap();
    assert!(!host.snapshot().active());
}

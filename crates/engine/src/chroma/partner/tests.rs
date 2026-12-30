//! Native mock companion and Chroma clients on isolated IPv4 loopback.
//! All colors stay in memory, with no desktop, credentials or devices.
use super::super::{
    Inventory, Kind, Policy, Rules,
    testing::{registration, send, with_server},
};
use super::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
};

mod failures;

#[test]
#[ignore = "requires Python and the private fixture from tools/check-chroma.py"]
fn python_companion() {
    use std::{
        path::Path,
        process::{Command, Stdio},
    };
    let python = std::env::var_os("UNSYNAPSED_TEST_PARTNER_PY").unwrap();
    assert!(Path::new(&python).is_absolute());
    let example =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../integrations/lighting/test_partner.py");
    with_server(|feed, discovery| {
        let game = game(discovery, "Simulator");
        custom(game);
        let session = Session::simulated(feed).unwrap();
        let mut peer = Command::new(python)
            .args(["-B", "-s"])
            .arg(example)
            .arg("--isolated-fixture")
            .env("UNSYNAPSED_TEST_PARTNER_PORT", port(&session).to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        stage(&session, Stage::Code);
        // Simulate a correct local confirmation without putting a code on
        // stdout, the command line or a persistent application surface.
        let code = session.shared.lock().unwrap().code.clone().unwrap();
        assert!(session.verify(&code));
        assert!(session.approve(&MAPPING));
        stage(&session, Stage::Active);
        session.pause();
        assert!(stage(&session, Stage::Paused).restored);
        link(game, 9);
        session.resume();
        assert!(!stage(&session, Stage::Active).restored);
        session.stop();
        assert!(stage(&session, Stage::Ended(End::Stopped)).restored);
        assert!(peer.wait().unwrap().success());
    });
}

const MAPPING: [u8; 5] = [5, 1, 0, 4, 1];
const HELLO: &str = r#"USL1 {"bridge":"Five lamps","zones":["Left","Top","Rear","Right","Desk"],"rate":10,"exclusive":true,"restore":true}"#;

fn port(session: &Session) -> u16 {
    let status = wait(session, |stage| matches!(stage, Stage::Connecting(_)));
    let Stage::Connecting(port) = status.stage else {
        unreachable!()
    };
    assert!(status.offer.is_none());
    port
}

fn wait(session: &Session, accept: impl Fn(Stage) -> bool) -> Status {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let status = session.update(true);
        if accept(status.stage) {
            return status;
        }
        assert!(
            Instant::now() < until && !status.stage.ended(),
            "{status:?}"
        );
        thread::park_timeout(Duration::from_millis(2));
    }
}

fn stage(session: &Session, expected: Stage) -> Status {
    wait(session, |stage| stage == expected)
}

fn game(discovery: u16, title: &str) -> u16 {
    let joined = send(
        discovery,
        "POST",
        "/razer/chromasdk",
        &registration(title, "game"),
    );
    joined["sessionid"].as_u64().unwrap() as u16
}

fn paint(game: u16, path: &str, rgb: u32) {
    let color = json!({"effect":"CHROMA_STATIC","param":{"color":rgb}});
    assert_eq!(send(game, "PUT", path, &color)["result"], 0);
}

fn link(game: u16, rgb: u32) {
    paint(game, "/chromasdk/chromalink", rgb);
}

fn custom(game: u16) {
    let colors = json!({
        "effect":"CHROMA_CUSTOM",
        "param":[0x030201, 0x060504, 0x090807, 0, 0x0f0e0d]
    });
    assert_eq!(
        send(game, "PUT", "/chromasdk/chromalink", &colors)["result"],
        0
    );
}

fn expected() -> Value {
    // Explicit black on channel four must not disclose a substitute color.
    json!([[13, 14, 15], [1, 2, 3], null, [0, 0, 0], [1, 2, 3]])
}

struct Client {
    wire: BufReader<TcpStream>,
    seq: u32,
}

impl Client {
    fn connect(session: &Session) -> Self {
        let socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port(session))).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket.set_nodelay(true).unwrap();
        Self {
            wire: BufReader::new(socket),
            seq: 0,
        }
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        self.wire.read_line(&mut line).unwrap();
        assert!(line.ends_with('\n') && line.len() <= 1024);
        let message: Value = serde_json::from_str(&line).unwrap();
        self.seq += 1;
        assert_eq!(message["seq"], self.seq);
        message
    }

    fn write(&mut self, line: &str) {
        self.wire.get_mut().write_all(line.as_bytes()).unwrap();
    }

    fn reply(&mut self, ack: &str) {
        self.write(&format!("{}\n", json!({"seq":self.seq, "ack":ack})));
    }

    // Heartbeats can precede a state change. Never hide a command with
    // effects from the test under a generic successful reply.
    fn next(&mut self, op: &str) -> Value {
        for _ in 0..8 {
            let msg = self.read();
            let other = msg["op"].as_str().unwrap();
            if op == other {
                return msg;
            }
            self.reply(match other {
                "wait" => "waiting",
                "idle" => "idle",
                "hold" => "owned",
                _ => panic!("expected {op}, saw {other}"),
            });
        }
        panic!("missing command {op}")
    }

    fn pair(session: &Session) -> (Self, String) {
        let mut client = Self::connect(session);
        client.write(&format!("{HELLO}\n"));
        let challenge = client.read();
        assert_eq!(challenge["op"], "pair");
        let code = challenge["code"].as_str().unwrap();
        assert!(code.len() == 8 && code.bytes().all(|b| b.is_ascii_digit()));
        assert_eq!(challenge["channels"], 5);
        assert_eq!(challenge["lease_ms"], 2000);
        client.reply("waiting");
        let status = stage(session, Stage::Code);
        let offer = status.offer.unwrap();
        assert_eq!(offer.zones, ["Left", "Top", "Rear", "Right", "Desk"]);
        assert_eq!(offer.bridge, "Five lamps");
        assert_eq!(offer.rate, 10);
        (client, code.into())
    }

    fn enroll(session: &Session) -> Self {
        let (mut client, code) = Self::pair(session);
        assert!(session.verify(&code));
        assert!(session.approve(&MAPPING));
        let request = client.next("review");
        assert_eq!(request["channels"], json!(MAPPING));
        client.reply("ready");
        client
    }

    fn end(&mut self) {
        self.next("end");
        self.reply("ended");
    }
}

#[test]
fn no_pairing_on_a_stopped_host_and_no_real_desktop_in_tests() {
    assert!(Session::simulated(&Feed::default()).is_none());
    with_server(|feed, _| assert!(Session::start(feed).is_none()));
}

#[test]
fn require_both_gestures_freeze_the_offer_and_mask_exact_channels() {
    with_server(|feed, discovery| {
        let game = game(discovery, "Arena");
        custom(game);
        let session = Session::simulated(feed).unwrap();
        assert!(session.follows(&feed.clone()));
        assert!(!session.follows(&Feed::default()));
        assert!(Session::simulated(feed).is_none());
        let (mut client, code) = Client::pair(&session);
        assert!(!session.approve(&MAPPING));
        assert_eq!(client.next("wait").as_object().unwrap().len(), 2);
        client.reply("waiting");
        assert!(session.verify(&code));
        assert!(!session.verify(&code));
        assert_eq!(session.status().stage, Stage::Review);
        assert!(!session.approve(&[0; 5]));
        assert!(!session.approve(&[2]));
        assert!(!session.approve(&[6; 5]));
        assert!(session.approve(&MAPPING));
        assert!(!session.approve(&[1; 5]));
        for _ in 0..2 {
            let review = client.next("review");
            assert_eq!(review.as_object().unwrap().len(), 4);
            assert_eq!(review["channels"], json!(MAPPING));
            assert_eq!(review["rate"], 10);
            assert_eq!(session.status().stage, Stage::Approval);
            client.reply("waiting");
        }
        client.next("review");
        client.reply("ready");
        let first = client.next("frame");
        assert_eq!(first.as_object().unwrap().len(), 3);
        assert_eq!(first["rgb"], expected());
        client.reply("applied");
        stage(&session, Stage::Active);
        client.next("hold");
        client.reply("owned");
        assert!(!session.approve(&[1; 5]));
        session.pause();
        client.next("restore");
        session.resume();
        assert_eq!(session.status().stage, Stage::Pausing);
        client.reply("restored");
        assert!(stage(&session, Stage::Paused).restored);
        client.next("idle");
        client.reply("idle");
        session.resume();
        assert_eq!(client.next("frame")["rgb"], expected());
        // Revoke while a frame is awaiting its acknowledgment.
        session.stop();
        client.reply("applied");
        client.next("restore");
        client.reply("restored");
        client.end();
        let done = stage(&session, Stage::Ended(End::Stopped));
        assert!(done.restored && done.offer.is_none());
        assert!(Session::simulated(feed).is_some());
    });
}

#[test]
fn limit_the_frame_rate_from_the_completed_receipt_and_drop_intermediate_frames() {
    with_server(|feed, discovery| {
        let game = game(discovery, "Arena");
        link(game, 255);
        let session = Session::simulated(feed).unwrap();
        let mut client = Client::enroll(&session);
        client.next("frame");
        for rgb in 1..=5 {
            link(game, rgb);
        }
        let before = Instant::now();
        client.reply("applied");
        let second = client.next("frame");
        assert!(before.elapsed() >= Duration::from_millis(100));
        assert_eq!(second["rgb"][0], json!([5, 0, 0]));
        client.reply("applied");
        session.stop();
        client.next("restore");
        client.reply("restored");
        client.end();
        stage(&session, Stage::Ended(End::Stopped));
    });
}

#[test]
fn observe_policy_priority_game_disconnect_and_model_isolation() {
    with_server(|feed, discovery| {
        let a = game(discovery, "Arena");
        let b = game(discovery, "Room");
        paint(a, "/chromasdk/keyboard", 1);
        paint(
            a,
            "/chromasdk/devid=0201203B-62F3-4C50-83DD-598BABD208E0",
            2,
        );
        let configure = |rules| {
            let mut inv = Inventory::default();
            inv.include(Kind::Link);
            feed.configure(inv, &rules);
        };
        configure(Rules::new());
        let session = Session::simulated(feed).unwrap();
        let mut client = Client::enroll(&session);
        client.next("idle");
        client.reply("idle");
        link(b, 128);
        let frame = |client: &mut Client, red| {
            assert_eq!(client.next("frame")["rgb"][0], json!([red, 0, 0]));
            client.reply("applied");
        };
        frame(&mut client, 128);
        link(a, 64);
        client.next("hold");
        client.reply("owned");
        configure(Rules::from([(
            "Arena".into(),
            Policy {
                priority: true,
                ..Default::default()
            },
        )]));
        frame(&mut client, 64);
        let exclude = Policy {
            excluded: Kind::Link.bit(),
            ..Default::default()
        };
        configure(Rules::from([
            ("Room".into(), exclude),
            (
                "Arena".into(),
                Policy {
                    paused: true,
                    ..Default::default()
                },
            ),
        ]));
        client.next("restore");
        client.reply("restored");
        client.next("idle");
        client.reply("idle");
        configure(Rules::new());
        frame(&mut client, 128);
        let leave = |p| assert_eq!(send(p, "DELETE", "/chromasdk", &Value::Null)["result"], 0);
        leave(b);
        frame(&mut client, 64);
        leave(a);
        client.next("restore");
        client.reply("restored");
        session.stop();
        client.end();
        assert!(stage(&session, Stage::Ended(End::Stopped)).restored);
    });
}

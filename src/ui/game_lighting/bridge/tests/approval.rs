//! All inputs go to egui offscreen. The companion is a private socket
//! with no controller or real desktop grants.
use super::*;
use crate::chroma::testing::{registration, send};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpStream},
};

fn draw(app: &mut App, ctx: &Context, input: RawInput) -> FullOutput {
    crate::ui::offscreen_frame(ctx, input, |ui| {
        app.poll_bridge(ctx, true);
        app.bridge_options(ui, Session::simulated);
    })
}

fn press(app: &mut App, ctx: &Context, key: &str, focused: bool) {
    draw(app, ctx, raw(vec![]));
    let frame = draw(app, ctx, raw(vec![]));
    let pos = position(&frame, tr(key)).unwrap_or_else(|| panic!("missing {key}"));
    for pressed in [true, false] {
        let mut input = raw(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
        input.focused = focused;
        draw(app, ctx, input);
    }
}

fn wait(app: &App, expected: impl Fn(Stage) -> bool) -> Stage {
    let session = app.game_lights.bridge.session.as_ref().unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let stage = session.update(true).stage;
        if expected(stage) {
            return stage;
        }
        assert!(Instant::now() < until && !stage.ended(), "{stage:?}");
        std::thread::park_timeout(Duration::from_millis(2));
    }
}

struct Companion(BufReader<TcpStream>);

impl Companion {
    fn answer(&mut self, expect: &str, ack: &str) -> Value {
        for _ in 0..8 {
            let mut line = String::new();
            self.0.read_line(&mut line).unwrap();
            let packet: Value = serde_json::from_str(&line).unwrap();
            let op = packet["op"].as_str().unwrap();
            let reply = match op {
                op if op == expect => ack,
                "wait" => "waiting",
                "idle" => "idle",
                "hold" => "owned",
                _ => panic!("expected {expect}, received {op}"),
            };
            writeln!(
                self.0.get_mut(),
                "{}",
                json!({"seq": packet["seq"], "ack":reply})
            )
            .unwrap();
            if op == expect {
                return packet;
            }
        }
        panic!("missing {expect}")
    }

    fn connect(app: &mut App, ctx: &Context) -> Self {
        press(app, ctx, "Pair", true);
        let Stage::Connecting(port) = wait(app, |s| matches!(s, Stage::Connecting(_))) else {
            unreachable!()
        };
        let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        writeln!(socket, "USL1 {}", json!({
            "bridge":"Save", "zones":["Desk","Rear"], "rate":10, "exclusive":true, "restore":true
        })).unwrap();
        let mut bridge = Self(BufReader::new(socket));
        let challenge = bridge.answer("pair", "waiting");
        wait(app, |s| s == Stage::Code);
        assert!(!app.bridge_streaming());
        app.game_lights
            .bridge
            .draft
            .code
            .push_str(challenge["code"].as_str().unwrap());
        press(app, ctx, "Confirm", true);
        assert!(app.game_lights.bridge.draft.code.is_empty());
        assert_eq!(app.game_lights.bridge.draft.channels, [0; 5]);
        press(app, ctx, SHARE, true);
        wait(app, |s| s == Stage::Review);
        press(app, ctx, "3", true);
        press(app, ctx, SHARE, true);
        assert!(!app.bridge_streaming());
        let choice = bridge.answer("review", "ready");
        assert_eq!(choice["channels"], json!([3, 0]));
        wait(app, Stage::enabled);
        bridge
    }
}

#[test]
fn only_a_visible_reviewed_bridge_counts_as_one_virtual_link() {
    with_server(|feed, discovery| {
        let (mut app, ctx, script) = setup(feed);
        let port = send(
            discovery,
            "POST",
            "/razer/chromasdk",
            &registration("Colors", "game"),
        )["sessionid"]
            .as_u64()
            .unwrap() as u16;
        let count = |app: &App| {
            let mut inventory = chroma::Inventory::default();
            let mut seen = BTreeSet::new();
            app.sdk_devices(&mut inventory, &mut seen);
            app.sdk_devices(&mut inventory, &mut seen);
            feed.configure(inventory, &Rules::new());
            send(port, "GET", "/chromasdk/status", &Value::Null)["count_link"]
                .as_u64()
                .unwrap()
        };
        assert_eq!(count(&app), 0);
        press(&mut app, &ctx, "Pair", false);
        assert!(!app.bridge_busy());
        let mut bridge = Companion::connect(&mut app, &ctx);
        assert_eq!(count(&app), 1);
        press(&mut app, &ctx, "Pause", true);
        wait(&app, |s| s == Stage::Paused);
        assert_eq!(count(&app), 0);
        press(&mut app, &ctx, "Continue", true);
        assert_eq!(count(&app), 1);
        let mut hidden = raw(vec![]);
        hidden
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .minimized = Some(true);
        draw(&mut app, &ctx, hidden);
        assert_eq!(count(&app), 0);
        bridge.answer("end", "ended");
        wait(&app, Stage::ended);
        app.poll_bridge(&ctx, true);
        assert!(!app.bridge_busy());
        assert_eq!(app.game_lights.bridge.draft.channels, [0; 5]);
        assert!(script.next_request().is_none());
    });
}

#[test]
fn management_opt_out_awaits_restoration_and_keeps_an_uncertain_reply_visible() {
    with_server(|feed, discovery| {
        let (mut app, ctx, script) = setup(feed);
        let mut bridge = Companion::connect(&mut app, &ctx);
        let port = send(
            discovery,
            "POST",
            "/razer/chromasdk",
            &registration("Colors", "game"),
        )["sessionid"]
            .as_u64()
            .unwrap() as u16;
        send(
            port,
            "PUT",
            "/chromasdk/chromalink",
            &json!({"effect":"CHROMA_STATIC","param":{"color":255}}),
        );
        assert_eq!(
            bridge.answer("frame", "applied")["rgb"],
            json!([[255, 0, 0], null])
        );
        wait(&app, |s| s == Stage::Active);
        app.hardware.lighting_disabled = true;
        app.poll_bridge(&ctx, true);
        assert!(!app.bridge_streaming() && app.bridge_busy());
        bridge.answer("restore", "unknown");
        wait(&app, Stage::ended);
        app.poll_bridge(&ctx, true);
        assert_eq!(app.desk.message.as_deref(), Some(UNKNOWN));
        assert_eq!(
            app.game_lights.bridge.ended,
            Some((End::Unconfirmed, false))
        );
        assert!(position(&draw(&mut app, &ctx, raw(vec![])), tr(UNKNOWN)).is_some());
        assert!(script.next_request().is_none());
    });
}

#[test]
fn exit_drains_the_final_reply_before_closing_and_surfaces_a_conflict_once() {
    with_server(|feed, discovery| {
        let (mut app, ctx, script) = setup(feed);
        let mut bridge = Companion::connect(&mut app, &ctx);
        let port = send(
            discovery,
            "POST",
            "/razer/chromasdk",
            &registration("Colors", "game"),
        )["sessionid"]
            .as_u64()
            .unwrap() as u16;
        send(
            port,
            "PUT",
            "/chromasdk/chromalink",
            &json!({"effect":"CHROMA_STATIC","param":{"color":255}}),
        );
        bridge.answer("frame", "applied");
        wait(&app, |s| s == Stage::Active);
        app.request_exit(&ctx);
        assert!(app.exit_after_io && !app.closing && app.bridge_busy());
        bridge.answer("restore", "conflict");
        wait(&app, Stage::ended);
        app.poll_tray(&ctx);
        assert!(!app.exit_after_io && !app.closing && !app.bridge_busy());
        assert_eq!(app.desk.message.as_deref(), Some(CONFLICT));
        assert!(!app.poll_bridge(&ctx, false));
        assert!(script.next_request().is_none());
    });
}

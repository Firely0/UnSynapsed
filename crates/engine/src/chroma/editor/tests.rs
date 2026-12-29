use super::*;
use crate::chroma::{
    Inventory, Kind, Policy, Rules,
    testing::{registration, send, with_server},
};
use std::{
    ffi::OsStr,
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
};

fn connect(port: u16, name: &str) -> u16 {
    let mut info = registration(name, "application");
    info["unsynapsed_editor"] = json!(1);
    info["device_supported"] = json!(["keyboard"]);
    send(port, "POST", "/razer/chromasdk", &info)["sessionid"]
        .as_u64()
        .unwrap() as u16
}

const ROUTE: &str = "/chromasdk/editor";

fn packet(token: u32, bytes: &[u8], offset: usize) -> Value {
    use std::fmt::Write;
    let mut data = String::new();
    for byte in bytes[offset..].iter().take(BLOCK) {
        write!(data, "{byte:02X}").unwrap();
    }
    json!({"token":token, "data":data, "play":true, "offset":offset, "size":bytes.len()})
}

fn keyboard(count: usize) -> Vec<u8> {
    Animation::from_frames(
        Kind::Keyboard,
        6,
        22,
        (0..count).map(|i| {
            (
                Duration::from_millis(55),
                vec![[1, (i % 217) as u8, 3]; 132],
            )
        }),
    )
    .unwrap()
    .encode()
}

#[test]
fn grant_is_one_shot_bound_to_the_session_and_never_paints_the_devices() {
    with_server(|feed, port| {
        let other = connect(port, "Other");
        let source = connect(port, "Local");
        let status = |port| send(port, "GET", ROUTE, &Value::Null);
        assert_eq!(status(source)["ready"], false);
        let identity = feed
            .editor_sources()
            .into_iter()
            .find(|s| s.title == "Local")
            .unwrap();
        let inbox = feed.receive_animation(&identity).unwrap();
        assert!(feed.receive_animation(&identity).is_none());
        assert_eq!(status(other)["token"], 0);
        let token = status(source)["token"].as_u64().unwrap() as u32;
        assert_ne!(token, 0);
        let p = packet(token, &keyboard(1), 0);
        assert_ne!(send(other, "PUT", ROUTE, &p)["result"], 0);
        assert!(matches!(inbox.poll(), Delivery::Waiting));
        assert_eq!(send(source, "PUT", ROUTE, &p)["open"], true);
        assert_eq!(status(source)["token"], 0);
        assert_ne!(send(source, "PUT", ROUTE, &p)["result"], 0);
        let Delivery::Received { clip, play } = inbox.poll() else {
            panic!("missing offer")
        };
        assert_eq!(clip.encode(), keyboard(1));
        assert!(play);
        assert_eq!(status(source)["open"], true);
        assert_eq!(status(other)["open"], false);
        assert!(!feed.snapshot().active());
        drop(inbox);
        assert_eq!(status(source)["open"], false);
        assert_ne!(send(source, "PUT", ROUTE, &p)["result"], 0);
        let inbox = feed.receive_animation(&identity).unwrap();
        send(source, "DELETE", "/chromasdk", &Value::Null);
        let _new = connect(port, "Local");
        assert!(feed.receive_animation(&identity).is_none());
        assert!(matches!(inbox.poll(), Delivery::Closed));
    });
}

#[test]
fn a_sender_cannot_finish_after_revocation_or_retract_an_accepted_clip() {
    with_server(|feed, port| {
        let client = connect(port, "Local");
        let source = &feed.editor_sources()[0];
        let accepted = keyboard(1);
        let closed = feed.receive_animation(source).unwrap();
        let late = closed.grant.clone();
        drop(closed);
        assert!(
            late.append(&packet(late.token, &accepted, 0), u8::MAX)
                .is_none()
        );
        drop(late);

        let dialog = feed.receive_animation(source).unwrap();
        let decode = dialog.grant.clone();
        *decode.phase.lock().unwrap() = Phase::Decoding;
        assert!(dialog.close().is_none());
        assert!(matches!(*decode.phase.lock().unwrap(), Phase::Closed));
        drop(decode);

        let dialog = feed.receive_animation(source).unwrap();
        assert_eq!(
            send(
                client,
                "PUT",
                ROUTE,
                &packet(dialog.grant.token, &accepted, 0)
            )["open"],
            true
        );
        send(client, "DELETE", "/chromasdk", &Value::Null);
        assert_eq!(dialog.close().unwrap().encode(), accepted);
    });
}

#[test]
fn ordinary_clients_ambiguous_titles_and_policy_changes_cannot_reuse_invitations() {
    with_server(|feed, port| {
        send(
            port,
            "POST",
            "/razer/chromasdk",
            &registration("Game", "game"),
        );
        assert!(feed.editor_sources().is_empty());
        let _ = connect(port, "Game");
        assert!(feed.editor_sources().is_empty());
        let _ = connect(port, "Eligible");
        let sources = feed.editor_sources();
        assert_eq!(sources.len(), 1);
        let source = &sources[0];
        let grant = feed.receive_animation(source).unwrap();
        feed.configure(
            Inventory::default(),
            &Rules::from([(
                "Eligible".to_owned(),
                Policy {
                    paused: true,
                    ..Default::default()
                },
            )]),
        );
        assert!(feed.editor_sources().is_empty());
        feed.configure(Inventory::default(), &Rules::new());
        assert!(matches!(grant.poll(), Delivery::Closed));
        let grant = feed.receive_animation(source).unwrap();
        let extra = connect(port, "Eligible");
        send(extra, "DELETE", "/chromasdk", &Value::Null);
        assert!(matches!(grant.poll(), Delivery::Closed));
    });
}

#[test]
fn chunks_are_ordered_bounded_and_validated_as_a_single_registered_canvas() {
    with_server(|feed, port| {
        let id = connect(port, "Local");
        let source = &feed.editor_sources()[0];
        let grant = feed.receive_animation(source).unwrap();
        let push = |request: &Value| feed.editor_request(grant.grant.owner, "PUT", request);
        let token = grant.grant.token;
        let bytes = keyboard(600);
        let mut first = packet(token, &bytes, 0);
        for wrong in [
            json!("bad"),
            json!(u64::MAX),
            json!(-1),
            json!(0),
            json!(animation::MAX_BYTES + 1),
        ] {
            first["size"] = wrong;
            assert!(push(&first).is_none());
        }
        first["size"] = json!(bytes.len());
        let mut second = packet(token, &bytes, BLOCK);
        assert!(push(&second).is_none());
        assert_eq!(push(&first).unwrap()["received"], BLOCK);
        assert!(push(&first).is_none());
        second["play"] = json!(false);
        assert!(push(&second).is_none());
        second["play"] = json!(true);
        second["data"] = json!("0z");
        assert!(push(&second).is_none());
        assert!(matches!(grant.poll(), Delivery::Waiting));
        assert_eq!(push(&packet(token, &bytes, BLOCK)).unwrap()["open"], true);
        let Delivery::Received { clip, .. } = grant.poll() else {
            panic!("expected clip")
        };
        assert_eq!(clip.encode(), bytes);
        drop(grant);
        for bad in [
            vec![0; 10],
            {
                let mut bytes = keyboard(1);
                bytes[17] = 1;
                bytes
            },
            Animation::from_frames(
                Kind::Link,
                1,
                5,
                [(Duration::from_millis(50), vec![[255; 3]; 5])],
            )
            .unwrap()
            .encode(),
        ] {
            let grant = feed.receive_animation(source).unwrap();
            let invalid = packet(grant.grant.token, &bad, 0);
            assert_ne!(send(id, "PUT", ROUTE, &invalid)["result"], 0);
            assert!(matches!(grant.poll(), Delivery::Closed));
        }
        let channel = Transfer {
            owner: source.id,
            generation: source.generation,
            token: 1,
            deadline: Instant::now(),
            phase: Mutex::new(Phase::Waiting),
        };
        assert!(channel.status().is_none());
        assert!(
            channel
                .append(&packet(1, &keyboard(1), 0), u8::MAX)
                .is_none()
        );
    });
}

pub(in crate::chroma) fn native_dialog(feed: &Feed, port: u16, exe: &OsStr) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("receive.chroma");
    let bytes = keyboard(1025);
    std::fs::write(&path, &bytes).unwrap();
    let mut child = Command::new(exe)
        .current_dir(dir.path())
        .arg(port.to_string())
        .arg("--editor-dialog")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().take(2) {
            if tx.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let check = || rx.recv_timeout(Duration::from_secs(15)).ok();
    let ready = check();
    let dialog = feed
        .editor_sources()
        .into_iter()
        .find(|s| s.title == "Editor test")
        .and_then(|s| feed.receive_animation(&s));
    let _ = input.write_all(b"G");
    let open = check();
    let received = dialog.as_ref().map(Dialog::poll);
    drop(dialog);
    let _ = input.write_all(b"C");
    drop(input);
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let status = child.wait().unwrap();
    reader.join().unwrap();
    assert_eq!(ready.as_deref(), Some("READY"));
    assert_eq!(open.as_deref(), Some("OPEN"));
    let Some(Delivery::Received { clip, play }) = received else {
        panic!("no editor transfer")
    };
    assert!(play);
    assert_eq!(clip.encode(), bytes);
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    assert!(status.success());
    assert!(feed.applications().is_empty());
    assert!(!feed.snapshot().active());
}

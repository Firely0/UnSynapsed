use super::*;
use crate::{
    games::{Game, LocalKeys},
    model::{Slot, WIRED},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
};

#[tokio::test(flavor = "current_thread")]
async fn first_input_refreshes_the_idle_socket_without_skipping_a_focus_event() -> Result<()> {
    let mut demand = Demand::default();
    let (input, mut peer) = UnixStream::pair()?;
    let mut events = tokio::io::BufReader::new(input);
    demand.request_input(Instant::now());
    let req = &demand.requests;
    timeout(INPUT_REFRESH, req.login.notified()).await?;
    assert!(
        !timeout(
            INPUT_REFRESH,
            Desktop::Hyprland.wait_for_focus(&mut events, REFRESH, None, &req.sample)
        )
        .await??
    );
    // Input polls keep the subscription alive without waking it each time.
    demand.request_input(Instant::now());
    let req = &demand.requests;
    assert!(
        timeout(Duration::from_millis(5), req.sample.notified())
            .await
            .is_err()
    );

    // An unlock and a buffered focus change both request a refresh. We
    // still need to revoke the prior token before taking the next sample.
    peer.write_all(b"activewindowv2>>1234\n").await?;
    assert!(!events.fill_buf().await?.is_empty());
    req.sample.notify_one();
    assert!(
        Desktop::Hyprland
            .wait_for_focus(&mut events, REFRESH, None, &req.sample)
            .await?
    );
    Ok(())
}

#[test]
fn only_unambiguous_session_sockets_are_candidates() {
    let endpoint = |values: &[(&str, &str)]| {
        Endpoint::from_env(|key| match key {
            "XDG_RUNTIME_DIR" => Some("/run/user/77".into()),
            "WAYLAND_DISPLAY" => Some("wayland-2".into()),
            _ => values
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, value)| value.into()),
        })
    };
    let sway = ("SWAYSOCK", "/run/user/77/sway-ipc.77.1234.sock");
    let niri = ("NIRI_SOCKET", "/run/user/77/niri.wayland-2.1234.sock");
    let hypr = ("HYPRLAND_INSTANCE_SIGNATURE", "example_1234");
    assert!(endpoint(&[sway]).unwrap().desktop == Desktop::Sway);
    assert!(endpoint(&[niri]).unwrap().desktop == Desktop::Niri);
    let h = endpoint(&[hypr]).unwrap();
    assert!(h.desktop == Desktop::Hyprland);
    assert_eq!(
        h.events,
        Path::new("/run/user/77/hypr/example_1234/.socket2.sock")
    );
    assert_eq!(
        h.command,
        Path::new("/run/user/77/hypr/example_1234/.socket.sock")
    );
    assert!(endpoint(&[]).is_none());
    assert!(endpoint(&[niri, sway]).is_none());
    assert!(endpoint(&[hypr, sway]).is_none());
    for invalid in [
        ("SWAYSOCK", "/run/user/77/wayland-2"),
        ("SWAYSOCK", "/tmp/other.sock"),
        ("NIRI_SOCKET", "/run/user/77/../other.sock"),
        ("NIRI_SOCKET", "local.sock"),
        ("HYPRLAND_INSTANCE_SIGNATURE", "one/two"),
        ("HYPRLAND_INSTANCE_SIGNATURE", ".."),
    ] {
        assert!(endpoint(&[invalid]).is_none());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_different_server_cannot_receive_any_request() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("session");
    let listener = UnixListener::bind(&socket)?;
    let (_, peer) = connect(&socket).await?;
    let _ = listener.accept().await?;
    for other in [
        Peer { pid: 0, ..peer },
        Peer {
            uid: u32::MAX,
            ..peer
        },
    ] {
        assert!(other.connect(&socket).await.is_err());
        let (mut server, _) = listener.accept().await?;
        assert_eq!(server.read(&mut [0; 1]).await?, 0);
    }
    let alias = dir.path().join("link");
    std::os::unix::fs::symlink(&socket, &alias)?;
    assert!(peer.connect(&alias).await.is_err());
    assert!(peer.connect(dir.path()).await.is_err());
    Ok(())
}

fn frame(kind: u32, body: &[u8]) -> Vec<u8> {
    let mut bytes = b"i3-ipc".to_vec();
    bytes.extend((body.len() as u32).to_ne_bytes());
    bytes.extend(kind.to_ne_bytes());
    bytes.extend(body);
    bytes
}
async fn expect(stream: &mut UnixStream, bytes: &[u8]) -> Result<()> {
    let mut read = vec![0; bytes.len()];
    stream.read_exact(&mut read).await?;
    assert_eq!(read, bytes);
    Ok(())
}
async fn subscribe(desktop: Desktop, events: &mut UnixStream) -> Result<()> {
    match desktop {
        Desktop::Sway => {
            expect(events, &frame(2, br#"["window","workspace","shutdown"]"#)).await?;
            events.write_all(&frame(2, br#"{"success":true}"#)).await?;
        }
        Desktop::Hyprland => {}
        Desktop::Niri => {
            expect(events, b"\"EventStream\"\n").await?;
            events.write_all(b"{\"Ok\":\"Handled\"}\n").await?;
        }
    }
    Ok(())
}
async fn reply(desktop: Desktop, mut stream: UnixStream, active: bool) -> Result<()> {
    let pid = std::process::id();
    match desktop {
        Desktop::Sway => {
            expect(&mut stream, &frame(4, b"")).await?;
            let tree = serde_json::json!({
                "focused":false,
                "nodes":[{"focused":false,"visible":true,"pid":1}],
                "floating_nodes":[{"focused":active,"visible":true,"pid":pid,"name":"spoof.exe"}]
            });
            stream
                .write_all(&frame(4, &serde_json::to_vec(&tree)?))
                .await?;
        }
        Desktop::Hyprland => {
            expect(&mut stream, b"j/activewindow").await?;
            let window =
                serde_json::json!({"pid":pid,"mapped":active,"hidden":false,"title":"spoof.exe"});
            stream.write_all(&serde_json::to_vec(&window)?).await?;
        }
        Desktop::Niri => {
            expect(&mut stream, b"\"FocusedWindow\"\n").await?;
            let window = serde_json::json!({"Ok":{"FocusedWindow":{"is_focused":active,"pid":pid,"app_id":"spoof.exe"}}});
            stream.write_all(&serde_json::to_vec(&window)?).await?;
            stream.write_all(b"\n").await?;
        }
    }
    Ok(())
}

async fn simulate(desktop: Desktop) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let display = temp.path().join("display");
    let events = temp.path().join("events");
    let command = if desktop == Desktop::Hyprland {
        temp.path().join("command")
    } else {
        events.clone()
    };
    let display_listener = UnixListener::bind(&display)?;
    let event_listener = UnixListener::bind(&events)?;
    let cli = (events != command)
        .then(|| UnixListener::bind(&command))
        .transpose()?;
    let command_listener = cli.as_ref().unwrap_or(&event_listener);
    let endpoint = Endpoint {
        desktop,
        display,
        events,
        command,
    };
    let mut focus = Focus::default();
    focus.demand.lock().unwrap().last = Some(Instant::now());
    let mut updates = Backend::Socket(endpoint)
        .watch(focus.demand.clone())
        .unwrap();
    focus.updates = Some(updates.clone());
    let links = Games::from([
        (
            "game".into(),
            Game {
                program: Some(std::env::current_exe()?),
                devices: [(WIRED, Slot::named(2, "Game"))].into(),
                ..Game::new_link()
            },
        ),
        (
            "spoof.exe".into(),
            Game {
                devices: [(WIRED, Slot::named(3, "Wrong"))].into(),
                ..Game::new_link()
            },
        ),
    ]);
    let (mut display, _) = display_listener.accept().await?;
    // No messages, global registrations or input privileges on the display.
    assert_eq!(display.read(&mut [0; 1]).await?, 0);
    let (mut events, _) = event_listener.accept().await?;
    subscribe(desktop, &mut events).await?;
    let event = match desktop {
        Desktop::Sway => frame(0x8000_0003, br#"{"change":"focus"}"#),
        Desktop::Hyprland => b"activewindowv2>>1234\n".to_vec(),
        Desktop::Niri => b"{\"WindowFocusChanged\":{\"id\":2}}\n".to_vec(),
    };
    for (i, active) in [true, false, true].into_iter().enumerate() {
        if i > 0 {
            events.write_all(&event).await?;
        }
        reply(desktop, command_listener.accept().await?.0, active).await?;
        updates
            .wait_for(|s| s.at.is_some() && s.window.program.is_some() == active)
            .await?;
        let window = focus.sample(false, None);
        assert_eq!(
            window.as_ref().unwrap().program.as_deref().cloned(),
            active.then(|| std::env::current_exe().unwrap())
        );
        assert!(window.as_ref().unwrap().id.is_none());
        assert_eq!(
            effective(&links, &[], window.as_ref()).0,
            if active { vec!["game"] } else { vec![] }
        );
    }
    drop(events);
    assert!(updates.changed().await.is_err());
    assert!(focus.sample(false, None).is_none());
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn three_compositors_follow_verified_pids_and_disconnect() -> Result<()> {
    for desktop in [Desktop::Sway, Desktop::Hyprland, Desktop::Niri] {
        timeout(Duration::from_secs(4), simulate(desktop)).await??;
    }
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn malformed_missing_and_ambiguous_focus_never_match() -> Result<()> {
    for (desktop, bytes) in [
        (Desktop::Sway, frame(4, br#"{"focused":false,"nodes":[{"focused":true,"pid":1,"visible":true},{"focused":true,"pid":2,"visible":true}]}"#)),
        (Desktop::Sway, frame(4, br#"{"focused":true,"pid":2,"visible":false}"#)),
        (Desktop::Sway, frame(4, br#"{"focused":true,"name":"game.exe"}"#)),
        (Desktop::Sway, frame(2, br#"{"focused":true,"pid":2,"visible":true}"#)),
        (Desktop::Sway, b"i3-ipc\xff\xff\xff\xff\x04\0\0\0".to_vec()),
        (Desktop::Hyprland, br#"{"pid":2,"hidden":true,"mapped":true}"#.to_vec()),
        (Desktop::Hyprland, br#"{"class":"game","title":"game.exe"}"#.to_vec()),
        (Desktop::Hyprland, b"{}".to_vec()),
        (Desktop::Niri, b"{\"Ok\":{\"FocusedWindow\":null}}\n".to_vec()),
        (Desktop::Niri, b"{\"Ok\":{\"FocusedWindow\":{\"pid\":null,\"is_focused\":true}}}\n".to_vec()),
        (Desktop::Niri, b"{\"Ok\":{\"FocusedWindow\":{\"pid\":-1,\"is_focused\":true}}}\n".to_vec()),
        (Desktop::Niri, b"{\"Err\":\"unavailable\"}\n".to_vec()),
    ] {
        let (client, mut server) = UnixStream::pair()?;
        server.write_all(&bytes).await?;
        server.shutdown().await?;
        assert!(desktop.focused(client, false).await.ok().and_then(|a|a.0).is_none());
    }
    assert!(process(0, 0).is_none());
    assert!(process(-1, 0).is_none());
    assert!(process(std::process::id() as i32, u32::MAX).is_none());
    Ok(())
}

#[test]
fn focus_switches_only_linked_outputs_and_preserves_running_rules() {
    let game = |path: &str, slot| Game {
        program: Some(path.into()),
        devices: [(WIRED, Slot::named(slot, "Example"))].into(),
        ..Game::new_link()
    };
    let mut games = Games::from([
        ("game.exe".into(), game("/games/game.exe", 2)),
        ("other.exe".into(), game("/games/other.exe", 3)),
        (
            "music".into(),
            Game {
                while_focused: false,
                ..game("/opt/music", 4)
            },
        ),
        (
            "inputs".into(),
            Game {
                mouse: Some(LocalKeys {
                    model: WIRED,
                    profile: "Example".into(),
                }),
                program: Some("/games/game.exe".into()),
                ..Game::new_link()
            },
        ),
    ]);
    let running = ["music".to_owned(), "game.exe".into()];
    for (path, expected) in [
        ("/games/game.exe", vec!["music", "game.exe"]),
        ("/games/other.exe", vec!["music", "other.exe"]),
        ("/unrelated/game.exe", vec!["music"]),
    ] {
        let mut window = Window {
            program: Some(Arc::new(path.into())),
            ..Default::default()
        };
        let (active, input) = effective(&games, &running, Some(&window));
        assert_eq!(active, expected);
        assert!(input.is_none());
        window.id = Some(7);
        assert_eq!(
            effective(&games, &running, Some(&window)).1.is_some(),
            path == "/games/game.exe"
        );
    }
    assert_eq!(effective(&games, &running, None).0, ["music"]);
    games.get_mut("game.exe").unwrap().removed = true;
    games.remove("other.exe");
    let w = Window {
        program: Some(Arc::new("/games/game.exe".into())),
        ..Default::default()
    };
    assert_eq!(effective(&games, &running, Some(&w)).0, ["music"]);
}

#[test]
fn diagnostics_and_restarted_helpers_cannot_grant_or_restore_a_focus_token() {
    let mut focus = Focus::default();
    let sample = |id| Sample {
        at: Some(Instant::now()),
        view: Some(View {
            pid: 42,
            id: Some(8),
            fullscreen: None,
        }),
        pointer: None,
        window: Window {
            program: Some(Arc::new("/games/app".into())),
            id,
            fullscreen: None,
        },
    };
    let (tx, rx) = watch::channel(sample(Some(2)));
    focus.updates = Some(rx);
    let info = FocusInfo {
        program: true,
        window: true,
        fullscreen: false,
    };
    assert_eq!(focus.info(), Some(info));
    assert!(!focus.demand.lock().unwrap().wants_input());
    let publisher = Publisher {
        requests: Default::default(),
        tx,
        demand: focus.demand.clone(),
        unlocked: false.into(),
    };
    assert_eq!(focus.sample(true, None).unwrap().id, Some(2));
    publisher.revoke();
    assert_eq!(focus.info(), Some(info));
    assert!(focus.sample(true, None).unwrap().id.is_none());
    drop(publisher);
    assert!(focus.info().is_none());
    let (helper, rx) = watch::channel(sample(None));
    focus.updates = Some(rx);
    assert_eq!(focus.info(), Some(info));
    assert!(focus.sample(true, None).unwrap().id.is_none());
    helper.send_replace(sample(Some(3)));
    assert_eq!(focus.sample(true, None).unwrap().id, Some(3));
}

#[test]
fn stale_disconnected_or_unconfirmed_windows_never_grant_input() {
    let mut focus = Focus::default();
    let (tx, rx) = watch::channel(Sample::default());
    focus.updates = Some(rx);
    let mark = |elapsed| {
        tx.send_replace(Sample {
            at: Some(Instant::now() - elapsed),
            view: None,
            pointer: None,
            window: Window {
                id: Some(5),
                program: Some(Arc::new("/games/test".into())),
                fullscreen: Some(true),
            },
        })
    };
    mark(Duration::ZERO);
    assert_eq!(focus.sample(false, None).unwrap().id, None);
    assert_eq!(focus.sample(true, None).unwrap().id, Some(5));
    mark(Duration::from_millis(650));
    let w = focus.sample(true, None).unwrap();
    assert!(w.id.is_none());
    assert_eq!(w.fullscreen, Some(true));
    mark(Duration::from_secs(10));
    assert!(focus.sample(true, None).is_none());
    mark(Duration::ZERO);
    drop(tx);
    assert!(focus.sample(true, None).is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn window_identity_and_real_fullscreen_are_independent() -> Result<()> {
    for (desktop,bytes,id,full) in [
        (Desktop::Sway,frame(4,br#"{"type":"workspace","focused":false,"fullscreen_mode":1,"nodes":[{"type":"con","id":6,"pid":42,"focused":true,"visible":true,"fullscreen_mode":0}]}"#),Some(6),Some(false)),
        (Desktop::Sway, frame(4,br#"{"type":"con","focused":false,"fullscreen_mode":1,"nodes":[{"focused":true,"visible":true,"id":1,"pid":42,"fullscreen_mode":0}]}"#),Some(1),Some(true)),
        (Desktop::Sway, frame(4,br#"{"focused":true,"visible":true,"pid":42,"fullscreen_mode":0}"#),None,Some(false)),
        (Desktop::Hyprland, br#"{"mapped":true,"hidden":false,"pid":42,"address":"0x43","fullscreen":1,"fullscreenClient":2}"#.to_vec(),Some(67),Some(false)),
        (Desktop::Hyprland, br#"{"mapped":true,"hidden":false,"pid":42,"address":"0x43","fullscreen":2,"fullscreenClient":0}"#.to_vec(),Some(67),Some(true)),
        (Desktop::Hyprland, br#"{"mapped":true,"hidden":false,"pid":42,"address":"0x0000","fullscreen":true}"#.to_vec(),None,Some(true)),
        (Desktop::Niri, b"{\"Ok\":{\"FocusedWindow\":{\"is_focused\":true,\"pid\":42,\"id\":3}}}\n".to_vec(),Some(3),None),
    ] {
        let (client, mut server) = UnixStream::pair()?;
        server.write_all(&bytes).await?;
        server.shutdown().await?;
        assert_eq!(desktop.focused(client, false).await?.0,Some(View {pid:42,id,fullscreen:full}));
    }
    Ok(())
}

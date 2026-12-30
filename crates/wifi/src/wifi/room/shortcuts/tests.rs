use super::*;
use crate::{
    catalog::backlight::Action::{Toggle, Up},
    studio::{Kind, Layer, Output as Device},
    wifi::{
        room::testing::fixture,
        scenes::{Review, Scenes},
        tests::{MAC, exchange, frame, variable},
    },
};
use std::io::{Read, Write};

fn turns() -> Turns {
    let mut result = Turns::default();
    result.push(Toggle);
    result
}

fn sample() -> Timeline {
    let mut layer = Layer::new(Kind::Static, 4000);
    layer.stops.values_mut().for_each(|c| *c = [200, 0, 0]);
    Timeline {
        level: 40,
        layers: vec![layer],
        ..Default::default()
    }
}

#[test]
fn stale_presses_mixed_layers_reopened_controllers_and_game_sessions_cannot_queue() -> Result<()> {
    let (mut c, q) = fixture(0x30d, 2);
    let (other, _) = fixture(0x30d, 2);
    let now = Instant::now();
    let original = c.instance();
    assert_ne!(original, other.instance());
    assert!(other.ticket_at(original, now).is_none());
    assert!(c.ticket_at(original, now - TRIGGER_LIFETIME).is_none());
    assert!(
        c.ticket_at(original, c.ready_since - Duration::from_millis(1))
            .is_none()
    );
    let ticket = c.ticket_at(original, now).unwrap();
    assert!(!c.shortcut_brightness(ticket, turns()));
    let base = sample();
    let mut mixed = base.clone();
    let mut local = Layer::new(Kind::Static, 4000);
    local.target = Some(Device::Mouse);
    mixed.layers.push(local);
    let mut scenes = Scenes::default();
    let reviewed = scenes.reviewed("Desk", Review::new(&mixed).unwrap());
    assert!(!c.shortcut_play(ticket, &reviewed));
    assert!(!c.shortcut_play(ticket, &Show::temporary(&base)?));
    let show = scenes.play("Desk", &base)?;
    c.playing = show.track();
    unsynapsed_engine::chroma::testing::with_server(|feed, _| {
        c.game_link().unwrap().follow(Some(feed));
        assert!(c.ticket_at(original, Instant::now()).is_none());
        assert!(!c.shortcut_play(ticket, &show));
        assert!(!c.shortcut_brightness(ticket, turns()));
        c.game_link().unwrap().follow(None);
    });
    assert!(q.try_recv().is_err());
    assert!(c.shortcut_play(ticket, &show));
    assert!(matches!(q.try_recv(), Ok(Some(Action::Shortcut(_)))));
    assert!(c.ticket_at(original, Instant::now()).is_none());
    c.waiting = false;
    assert!(!c.shortcut_brightness(ticket, turns()));
    let fresh = c.stream_ticket().unwrap();
    scenes.changed(&Default::default());
    assert!(!c.shortcut_play(fresh, &show));
    c.stop();
    assert!(!c.shortcut_brightness(fresh, turns()));
    assert!(q.try_recv().is_err());
    Ok(())
}

#[test]
fn level_changes_are_per_stream_and_preserve_the_shared_scene_clock() -> Result<()> {
    let mut book = Scenes::default();
    let t = sample();
    let mut lamp = book.play("Desk", &t)?;
    let neighbor = book.play("Desk", &t)?;
    let first = lamp.track().unwrap();
    let mut memory = Memory::default();
    adjust(0x30f, &mut memory, &turns(), &first, &mut lamp)?;
    assert_eq!(lamp.timeline().level, 0);
    assert!(adjust(0x30f, &mut memory, &turns(), &first, &mut lamp).is_err());
    let other = book.play("Other", &t)?.track().unwrap();
    assert!(adjust(0x30f, &mut memory, &turns(), &other, &mut lamp).is_err());
    let mut next = turns();
    next.push(Up);
    next.push(Up);
    adjust(0x30f, &mut memory, &next, &lamp.track().unwrap(), &mut lamp)?;
    assert_eq!(lamp.track().unwrap().level(), 42);
    assert_eq!(lamp.timeline().level, 42);
    assert_eq!(first.level(), 40);
    assert_eq!(neighbor.track().unwrap().level(), 40);
    assert_eq!(book.play("Desk", &t)?.track().unwrap().level(), 40);
    let now = Instant::now();
    assert_eq!(neighbor.start(now), lamp.start(now));
    assert!(neighbor.track().unwrap().same(&lamp.track().unwrap()));
    Ok(())
}

#[test]
fn a_live_shortcut_reads_but_never_writes_brightness_or_extends_an_unverified_strip() {
    exchange(
        false,
        |mut s| {
            let owner = [3, 0, 1, 1, 10, 11, 12, 13, 14, 15];
            for n in [96, 96, 48] {
                for (class, op, data) in [
                    (18, 0x8d, &[3, 16][..]),
                    (18, 0x89, &MAC),
                    (0, 0x84, &owner),
                    (0, 0x84, &owner),
                    (15, 0x84, &[0, 0, 192]),
                    (15, 0x88, &[1, 26, n]),
                ] {
                    let packet = frame(&s);
                    assert_eq!(packet[6..8], [class, op]);
                    s.write_all(&variable(class, op, data)).unwrap();
                }
            }
            assert_eq!(s.read(&mut [0]).unwrap(), 0);
        },
        |mut channel| {
            let (mut c, q) = fixture(0x310, MAC[5]);
            let show = Scenes::default().play("Desk", &sample()).unwrap();
            let ticket = c.stream_ticket().unwrap();
            assert!(c.shortcut_play(ticket, &show));
            let sink = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            socket.connect(sink.local_addr().unwrap()).unwrap();
            channel.owner = Some([10, 11, 12, 13, 14, 15]);
            let mut out = Output {
                light: c.light,
                lease: Lease::simulated(c.options),
                channel,
                socket,
                options: c.options,
                link: Arc::default(),
                suspended: None,
            };
            let mut player = Player::default();
            for (i, color) in [[80, 0, 0], [0; 3], [80, 0, 0]].into_iter().enumerate() {
                if i != 0 {
                    c.waiting = false;
                    c.playing = player.name();
                    assert!(c.shortcut_brightness(c.stream_ticket().unwrap(), turns()));
                }
                out.check().unwrap();
                let result = player.action(&mut out, q.try_recv().unwrap().unwrap());
                if i == 2 {
                    assert!(
                        result
                            .unwrap_err()
                            .to_string()
                            .starts_with("Strip length changed")
                    );
                    break;
                }
                result.unwrap();
                sink.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                let mut bytes = [0; 320];
                assert_eq!(sink.recv(&mut bytes).unwrap(), 304);
                assert_eq!(bytes[14..17], color);
                assert_eq!(bytes[158..302], [0; 144]);
            }
            sink.set_nonblocking(true).unwrap();
            assert_eq!(
                sink.recv(&mut [0; 320]).unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        },
    );
}

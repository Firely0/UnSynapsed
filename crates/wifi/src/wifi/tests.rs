//! Loopback fixture acting as a light. The application has no loopback
//! exception. Only these tests connect a Session to an existing local stream.
use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

const ADDRESS: Ipv4Addr = Ipv4Addr::new(192, 168, 4, 12);
pub(super) const MAC: [u8; 6] = [0x32, 0x12, 0x43, 0x65, 0x55, 0xaa];
fn light() -> Light {
    Light {
        ip: ADDRESS,
        pid: 0x30c,
        mac: MAC,
    }
}
fn checksum(data: &[u8]) -> u8 {
    data[2..data.len() - 2].iter().fold(0, |a, b| a ^ b)
}

pub(super) fn frame(mut io: &TcpStream) -> Vec<u8> {
    let mut head = [0; 4];
    io.read_exact(&mut head).unwrap();
    let n = u16::from_be_bytes([head[2], head[3]]) as usize;
    let mut bytes = head.to_vec();
    bytes.resize(n, 0);
    io.read_exact(&mut bytes[4..]).unwrap();
    bytes
}
pub(super) fn variable(class: u8, op: u8, data: &[u8]) -> Vec<u8> {
    let mut r = vec![
        2,
        0,
        0,
        10 + data.len() as u8,
        0,
        data.len() as u8,
        class,
        op,
    ];
    r.extend_from_slice(data);
    r.extend_from_slice(&[0, 0]);
    let last = r.len() - 2;
    r[last] = checksum(&r);
    r
}
pub(super) fn exchange(
    bridge: bool,
    server: impl FnOnce(TcpStream) + Send + 'static,
    client: impl FnOnce(Session<TcpStream>),
) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut channel = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    for stream in [&mut channel, &mut peer] {
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream.set_nodelay(true).unwrap();
    }
    let device = thread::spawn(move || {
        let hello = frame(&peer);
        assert_eq!(&hello[..8], &[0xaa, 0, 0, 19, 2, 9, 0x12, 2]);
        assert_eq!(hello[17], checksum(&hello));
        assert!(hello[8..17].iter().all(|b| b >> 4 < 10 && b & 15 < 10));
        let r = if bridge {
            vec![0xaa, 2, 0, 5, 2]
        } else {
            variable(0x12, 2, &[])
        };
        peer.write_all(&r[..2]).unwrap();
        peer.write_all(&r[2..]).unwrap();
        server(peer);
    });
    client(Session::start(channel).unwrap());
    device.join().unwrap();
}

#[test]
fn variable_light_rechecks_identity_and_verifies_brightness() {
    exchange(
        false,
        |mut s| {
            assert_eq!(frame(&s), [0, 0, 0, 10, 0, 0, 0x12, 0x8d, 0x95, 0]);
            s.write_all(&variable(0x12, 0x8d, &[3, 13])).unwrap();
            assert_eq!(frame(&s), [0, 0, 0, 10, 0, 0, 0x12, 0x89, 0x91, 0]);
            s.write_all(&variable(0x12, 0x89, &MAC)).unwrap();
            for (op, expected, raw) in [
                (0x84, &[0, 0][..], 27),
                (4, &[0, 0, 128][..], 128),
                (0x84, &[0, 0][..], 128),
            ] {
                if op == 4 {
                    let mode = frame(&s);
                    assert_eq!(&mode[6..8], &[0, 0x84]);
                    s.write_all(&variable(0, 0x84, &[0, 0, 1, 1])).unwrap();
                }
                let r = frame(&s);
                assert_eq!(&r[6..8], &[15, op]);
                assert_eq!(&r[8..r.len() - 2], expected);
                assert_eq!(r[r.len() - 2], checksum(&r));
                s.write_all(&variable(15, op, &[0, 0, raw])).unwrap();
            }
        },
        |mut s| {
            s.verify(Light {
                pid: 0x30d,
                ..light()
            })
            .unwrap();
            s.apply(0x30d, Setting::Chroma(50)).unwrap();
        },
    );
}

#[test]
fn bridge_setup_and_normal_envelope() {
    exchange(
        true,
        |mut s| {
            for (op, answer) in [(0x8d, &[3, 12][..]), (0x89, &MAC[..]), (12, &[][..])] {
                assert_eq!(frame(&s), [0xaa, 0, 0, 5, op]);
                let mut r = vec![0xaa, 2, 0, 5 + answer.len() as u8, op];
                r.extend_from_slice(answer);
                s.write_all(&r).unwrap();
            }
            let mut r = frame(&s);
            assert_eq!(&r[..5], &[0xaa, 0, 0, 95, 0]);
            assert_eq!(&r[5..16], &[0, 0, 0, 0, 0, 3, 3, 0x83, 0, 32, 0]);
            assert_eq!(r[93], checksum(&r[5..]));
            r[1] = 2;
            r[5] = 2;
            r[15] = 255;
            r[93] = checksum(&r[5..]);
            s.write_all(&r).unwrap();
            let v = frame(&s);
            assert_eq!(&v[..7], &[0xaa, 0, 0, 19, 5, 4, 8]);
            assert_eq!(&v[7..], b"Testabcd1234");
            s.write_all(&[0xaa, 2, 0, 7, 5, 1, 0]).unwrap();
        },
        |mut s| {
            s.verify(light()).unwrap();
            s.identify().unwrap();
            assert_eq!(s.brightness(true).unwrap(), 100);
            assert!(s.join("", "abcd1234").is_err());
            s.join("Test", "abcd1234").unwrap();
        },
    );
}

#[test]
fn unexpected_mac_and_invalid_ack_are_not_accepted() {
    exchange(
        true,
        |mut s| {
            for (op, answer) in [(0x8d, &[3, 12][..]), (0x89, &[1, 2, 3, 4, 5, 6][..])] {
                assert_eq!(frame(&s)[4], op);
                let mut r = vec![0xaa, 2, 0, answer.len() as u8 + 5, op];
                r.extend_from_slice(answer);
                s.write_all(&r).unwrap();
            }
            let mut b = [0; 1];
            assert_eq!(s.read(&mut b).unwrap(), 0);
        },
        |mut s| assert!(s.verify(light()).is_err()),
    );
    for r in [
        vec![0xaa, 2, 0, 4],
        vec![0xaa, 2, 0, 7, 5, 0, 3],
        vec![0xaa, 3, 0, 7, 5, 1, 0],
        vec![0xaa, 2, 0, 7, 6, 1, 0],
    ] {
        exchange(
            true,
            move |mut s| {
                assert_eq!(frame(&s)[4], 5);
                s.write_all(&r).unwrap();
            },
            |mut s| {
                let e = s.join("Test", "abcd1234").unwrap_err();
                assert!(!format!("{e:#}").contains("abcd1234"));
            },
        );
    }
}

#[test]
fn power_and_temperature_preserve_channels_and_read_back() {
    exchange(
        false,
        |mut stream| {
            for (class, op, request, reply) in [
                (0, 0x84, &[][..], &[0, 0, 0, 2][..]),
                (0, 4, &[0, 0, 1, 2, 0, 0, 0, 0, 0, 0], &[]),
                (0, 0x84, &[], &[0, 0, 1, 2]),
                (3, 0x81, &[0, 32], &[0, 32, 0x0b, 0xb8]),
                (0, 0x84, &[], &[0, 0, 1, 2]),
                (3, 1, &[0, 32, 0x0f, 0xa0], &[]),
                (3, 0x81, &[0, 32], &[0, 32, 0x0f, 0xa0]),
                (0x14, 0x80, &[1], &[1, 2]),
                (0x14, 0x81, &[2], &[2, 100, 127]),
            ] {
                let q = frame(&stream);
                assert_eq!(&q[6..8], &[class, op]);
                assert_eq!(&q[8..q.len() - 2], request);
                let mut event = variable(0, 1, &[1]);
                event[0] = 10;
                stream.write_all(&event).unwrap();
                stream.write_all(&variable(class, op, reply)).unwrap();
            }
        },
        |mut s| {
            s.apply(0x316, Setting::Power(true)).unwrap();
            assert!(s.apply(0x316, Setting::Temperature(7000)).is_err());
            assert!(s.apply(0x317, Setting::Temperature(4000)).is_err());
            s.apply(0x316, Setting::Temperature(4000)).unwrap();
            let e = s.apply(0x317, Setting::Chroma(65)).unwrap_err();
            assert!(e.to_string().contains("50%"));
        },
    );
}
#[test]
fn wrong_readback_and_corrupt_frame_fail_closed() {
    exchange(
        false,
        |mut s| {
            for (i, op) in [0x83, 3, 0x83, 0x83].into_iter().enumerate() {
                if op == 3 {
                    assert_eq!(&frame(&s)[6..8], &[0, 0x84]);
                    s.write_all(&variable(0, 0x84, &[0, 0, 1, 1])).unwrap();
                }
                let q = frame(&s);
                assert_eq!(q[7], op);
                assert_eq!(q[5], 3);
                if op == 3 {
                    assert_eq!(q[10], 204);
                }
                let mut r = variable(3, op, &[0, 32, 0]);
                if i == 3 {
                    r[10] ^= 1;
                }
                s.write_all(&r).unwrap();
            }
        },
        |mut s| {
            assert!(s.apply(0x30d, Setting::White(80)).is_err());
            assert!(s.brightness(true).is_err());
        },
    );
}

#[test]
fn store_contains_only_identity_and_requires_a_local_supported_light() {
    let l = light();
    assert!(l.saved());
    let v = serde_json::to_value(l).unwrap();
    assert_eq!(v.as_object().unwrap().len(), 3);
    assert_eq!(serde_json::from_value::<Light>(v).unwrap(), l);
    assert!(
        !Light {
            ip: network::AP,
            ..l
        }
        .saved()
    );
    assert!(!Light { pid: 0xe8, ..l }.saved());
    assert!(l.same(Light {
        ip: Ipv4Addr::new(192, 168, 4, 15),
        ..l
    }));
}

#[test]
fn saving_lights_refuses_stale_or_unreadable_lists() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("settings/lights.json");
    let first = [light()];
    save_at(&path, &first, &[])?;
    let mut replacement = light();
    replacement.ip = Ipv4Addr::new(192, 168, 4, 77);
    save_at(&path, &[replacement], &first)?;
    assert!(save_at(&path, &[], &first).is_err());
    assert_eq!(load_at(&path)?, [replacement]);
    std::fs::write(&path, b"incomplete")?;
    assert!(save_at(&path, &[], &[replacement]).is_err());
    assert_eq!(std::fs::read(path)?, b"incomplete");
    Ok(())
}

#[test]
fn aether_zone_is_rechecked_and_verified_in_a_single_session() {
    use crate::catalog::{
        Value,
        presets::{Palette, Preset},
    };
    for stale in [true, false] {
        exchange(
            false,
            move |mut s| {
                let mut reply = |class: u8, op: u8, expected: &[u8], answer: &[u8]| {
                    let r = frame(&s);
                    assert_eq!(&r[6..8], &[class, op]);
                    assert_eq!(&r[8..r.len() - 2], expected);
                    s.write_all(&variable(class, op, answer)).unwrap();
                };
                let call = &[0, 0];
                let ids = &[0, 1, 2, 3, 7];
                let prior = &[0, 5, 1, 0, 0, 1, 0, 255, 0];
                let after = &[0, 5, 7, 2, 3, 2, 8, 18, 220, 44, 144, 33];
                reply(15, 0x81, call, ids);
                reply(15, 0x82, call, prior);
                reply(0, 0x84, &[], &[0, 0, 1, 1]);
                reply(15, 0x81, call, ids);
                reply(15, 0x82, call, if stale { &after[..] } else { &prior[..] });
                if stale {
                    assert_eq!(s.read(&mut [0; 1]).unwrap(), 0);
                } else {
                    reply(15, 2, after, after);
                    reply(15, 0x81, call, ids);
                    reply(15, 0x82, call, after);
                }
            },
            move |mut s| {
                let old = s.effects(0x30d).unwrap();
                let setting = Value::Preset(Preset::Starlight {
                    duration: 3,
                    palette: Palette::Pair([8, 18, 220], [44, 144, 33]),
                });
                let result = s.apply(0x30d, Setting::Effect(old, setting));
                if stale {
                    assert!(result.unwrap_err().to_string().contains("changed"));
                } else {
                    result.unwrap();
                }
            },
        );
    }
}

#[test]
fn aether_scope_checks_connection_mode_owner_and_extension_length() {
    let owner = [10, 11, 12, 13, 14, 15];
    let target = Light {
        pid: 0x310,
        ..light()
    };
    exchange(
        false,
        move |mut stream| {
            let mut reply = |class: u8, op: u8, payload: &[u8], data: &[u8]| {
                let f = frame(&stream);
                assert_eq!(f[6..8], [class, op]);
                assert_eq!(&f[8..f.len() - 2], payload);
                stream.write_all(&variable(class, op, data)).unwrap();
            };
            let active = [3, 0, 1, 1, 10, 11, 12, 13, 14, 15];
            reply(0x12, 0x8d, &[], &[3, 16]);
            reply(0x12, 0x89, &[], &MAC);
            reply(0, 0xca, &[], &owner);
            reply(0, 0x84, &[], &[0, 0, 1, 1]);
            reply(0, 4, &[3, 0, 255, 1, 10, 11, 12, 13, 14, 15], &[]);
            reply(0, 0x84, &[], &active);
            reply(15, 0x88, &[0, 0], &[1, 26, 96]);
            reply(0x12, 0x8d, &[], &[3, 16]);
            reply(0x12, 0x89, &[], &MAC);
            reply(0, 0x84, &[], &active);
            reply(0, 4, &[0, 255, 255, 255, 0, 0, 0, 0, 0, 0], &[]);
            reply(0, 0x84, &[], &[0, 0, 1, 1]);
        },
        move |mut s| {
            assert_eq!(s.acquire(target).unwrap(), owner);
            assert_eq!(s.strip_length().unwrap(), 96);
            s.release(target).unwrap();
            assert_eq!(s.owner, None);
        },
    );
}
#[test]
fn aether_does_not_release_a_different_controller_or_accept_bad_led_counts() {
    let target = Light {
        pid: 0x310,
        ..light()
    };
    exchange(
        false,
        |mut s| {
            for (class, op, data) in [
                (15, 0x88, &[1, 26, 0][..]),
                (15, 0x88, &[2, 26, 12]),
                (15, 0x88, &[1, 26, 241]),
                (18, 0x8d, &[3, 16]),
                (18, 0x89, &MAC),
                (0, 0x84, &[3, 0, 1, 1, 2, 3, 4, 5, 6, 7]),
            ] {
                assert_eq!(frame(&s)[6..8], [class, op]);
                s.write_all(&variable(class, op, data)).unwrap();
            }
            assert_eq!(s.read(&mut [0; 1]).unwrap(), 0);
        },
        |mut s| {
            for _ in 0..3 {
                assert!(s.strip_length().is_err());
            }
            s.owner = Some([1, 2, 3, 4, 5, 6]);
            assert!(
                s.release(target)
                    .unwrap_err()
                    .to_string()
                    .contains("changed hands")
            );
        },
    );
}
#[test]
fn saved_layout_follows_hardware_across_ip_changes_only() {
    let l = light();
    let moved = Light {
        ip: Ipv4Addr::new(192, 168, 4, 88),
        ..l
    };
    let mut lookalike = l;
    lookalike.mac[0] ^= 16;
    assert_eq!(lookalike.suffix(), l.suffix());
    assert_eq!(l.key(), moved.key());
    assert_ne!(l.key(), lookalike.key());
}

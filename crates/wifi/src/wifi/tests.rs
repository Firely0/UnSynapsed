//! In-memory scripts and loopback fixtures acting as a light. The application
//! has no loopback exception.
use super::*;
use std::{
    io::{Cursor, Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

const ADDRESS: Ipv4Addr = Ipv4Addr::new(192, 168, 4, 12);
pub(super) use crate::wifi::room::testing::MAC;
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
pub(super) type Writes = Arc<Mutex<Vec<Vec<u8>>>>;

pub(super) struct Script {
    input: Cursor<Vec<u8>>,
    writes: Writes,
}
impl Read for Script {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.input.read(b)
    }
}
impl Write for Script {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if b[7] < 128 && b[6] != 0x12 {
            self.writes.lock().unwrap().push(b[6..b.len() - 2].to_vec());
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(super) fn session(data: Vec<u8>, writes: &Writes) -> Result<Session<Script>> {
    Session::start(Script {
        input: Cursor::new(data),
        writes: writes.clone(),
    })
}

#[test]
fn variable_replies_follow_the_wire_length_without_consuming_the_next_reply() -> Result<()> {
    let mut brightness = variable(15, 0x84, &[0, 0, 200]);
    brightness[5] = 0;
    let crc = brightness.len() - 2;
    brightness[crc] = checksum(&brightness);
    let mut responses = variable(0x12, 2, &[]);
    responses.extend(brightness);
    responses.extend(variable(15, 0x88, &[1, 26, 96]));
    let mut light = session(responses, &Writes::default())?;
    assert_eq!(light.command(15, 0x84, &[0, 0])?, [0, 0, 200]);
    assert_eq!(light.command(15, 0x88, &[])?, [1, 26, 96]);
    Ok(())
}

#[test]
fn an_interrupted_optional_read_cannot_arm_streaming() -> Result<()> {
    for (owned, complete) in [(true, false), (true, true), (false, false)] {
        let mut data = variable(0x12, 2, &[]);
        data.extend(variable(15, 0x84, &[0, 0, 200]));
        let mut mode = vec![if owned { 3 } else { 0 }, 0, 1, 1];
        if owned {
            mode.extend(MAC);
        }
        data.extend(variable(0, 0x84, &mode));
        data.extend(variable(15, 0x88, &[1, 26, 96]));
        data.extend(variable(15, 0x81, &[]));
        // Unsupported effects are optional. EOF during the reply loses
        // the control channel even though mode and strip length were valid.
        if complete {
            data.extend(variable(15, 0x82, &[]));
        }
        let writes = Writes::default();
        let mut channel = session(data, &writes)?;
        channel.owner = owned.then_some(MAC);
        let result = channel.read(room_lights::STRIP);
        assert_eq!(channel.interrupted(), !complete);
        assert!(writes.lock().unwrap().is_empty());
        if owned && !complete {
            assert!(result.is_err());
        } else {
            let partial = result?;
            assert_eq!(partial.strip, Some(96));
            assert_eq!(partial.power, Some(true));
            assert!(partial.effects.is_none());
        }
    }
    Ok(())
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

fn reply(s: &mut TcpStream, bridge: bool, class: u8, op: u8, request: &[u8], data: &[u8]) {
    let mut r = frame(s);
    if !bridge {
        assert_eq!(&r[6..8], &[class, op]);
        assert_eq!(&r[8..r.len() - 2], request);
        assert_eq!(r[r.len() - 2], checksum(&r));
        s.write_all(&variable(class, op, data)).unwrap();
    } else if class == 0x12 {
        assert_eq!(&r[..5], &[0xaa, 0, 0, 5 + request.len() as u8, op]);
        assert_eq!(&r[5..], request);
        let mut answer = vec![0xaa, 2, 0, 5 + data.len() as u8, op];
        answer.extend_from_slice(data);
        s.write_all(&answer).unwrap();
    } else {
        assert_eq!(&r[..5], &[0xaa, 0, 0, 95, 0]);
        assert_eq!(&r[10..13], &[request.len() as u8, class, op]);
        assert_eq!(&r[13..13 + request.len()], request);
        assert!(r[13 + request.len()..93].iter().all(|n| *n == 0));
        assert_eq!(r[93], checksum(&r[5..]));
        r[1] = 2;
        r[5] = 2;
        r[10] = data.len() as u8;
        r[13..93].fill(0);
        r[13..13 + data.len()].copy_from_slice(data);
        r[93] = checksum(&r[5..]);
        s.write_all(&r).unwrap();
    }
}
fn key_identity(s: &mut TcpStream, bridge: bool, mac: &[u8; 6]) {
    reply(s, bridge, 0x12, 0x8d, &[], &[3, 12]);
    reply(s, bridge, 0x12, 0x89, &[], mac);
}

#[test]
fn network_rename_requires_the_reviewed_name_identity_free_owner_and_fresh_readback() {
    // Both IoT envelopes, with no discovery, name broadcasts or real device.
    for bridge in [false, true] {
        let pid = if bridge { KEY_LIGHT } else { 0x30d };
        let target = Light { pid, ..light() };
        for case in ["changed", "busy", "moved", "refused", "ok"] {
            exchange(
                bridge,
                move |mut s| {
                    let identify = |s: &mut TcpStream, mac: &[u8; 6]| {
                        reply(s, bridge, 0x12, 0x8d, &[], &pid.to_be_bytes());
                        reply(s, bridge, 0x12, 0x89, &[], mac);
                    };
                    identify(&mut s, &MAC);
                    reply(&mut s, bridge, 0x12, 0x88, &[], b"\x04Desk");
                    if case != "changed" {
                        identify(&mut s, if case == "moved" { &[6; 6] } else { &MAC });
                        if case != "moved" {
                            if bridge {
                                let owner = if case == "busy" {
                                    [1, 1, 2, 3, 4, 5, 6, 0]
                                } else {
                                    [0; 8]
                                };
                                reply(&mut s, bridge, 0, 0xc9, &[], &owner);
                            } else {
                                let state = if case == "busy" {
                                    [3, 0, 1, 1, 1, 2, 3, 4, 5, 6]
                                } else {
                                    [0, 0, 1, 1, 0, 0, 0, 0, 0, 0]
                                };
                                reply(&mut s, bridge, 0, 0x84, &[], &state);
                            }
                            if case != "busy" {
                                reply(&mut s, bridge, 0x12, 8, b"\x04Left", &[]);
                                identify(&mut s, &MAC);
                                reply(
                                    &mut s,
                                    bridge,
                                    0x12,
                                    0x88,
                                    &[],
                                    if case == "ok" {
                                        b"\x04Left"
                                    } else {
                                        b"\x04Desk"
                                    },
                                );
                            }
                        }
                    }
                    finished(&mut s);
                },
                |mut s| {
                    assert!(s.rename_network(target, "Desk", "Left").is_err());
                    s.verify(target).unwrap();
                    assert!(s.rename_network(target, "Desk", "").is_err());
                    let before = if case == "changed" { "Old" } else { "Desk" };
                    let result = s.rename_network(target, before, "Left");
                    assert_eq!(result.is_ok(), case == "ok", "{case}");
                    if let Ok(confirmed) = result {
                        assert_eq!(confirmed, "Left");
                    }
                },
            );
        }
    }
}
fn finished(s: &mut TcpStream) {
    assert_eq!(s.read(&mut [0; 1]).unwrap(), 0);
}

#[test]
fn key_light_checks_owner_and_identity_before_each_edit_without_grabbing_or_releasing() {
    for bridge in [true, false] {
        for (busy, changed) in [(false, false), (true, false), (false, true)] {
            exchange(
                bridge,
                move |mut s| {
                    key_identity(&mut s, bridge, &MAC);
                    reply(&mut s, bridge, 0, 0xc9, &[], &[0; 72]);
                    reply(&mut s, bridge, 3, 0x81, &[0, 32], &[0, 32, 0x0b, 0xb8]);
                    key_identity(&mut s, bridge, if changed { &[5; 6] } else { &MAC });
                    if !changed {
                        if busy {
                            reply(
                                &mut s,
                                bridge,
                                0,
                                0xc9,
                                &[],
                                &[1, 1, 2, 3, 4, 5, 6, 2, b'p', b'c'],
                            );
                        } else {
                            reply(&mut s, bridge, 0, 0xc9, &[], &[0; 8]);
                            reply(&mut s, bridge, 3, 1, &[0, 32, 0x0f, 0xa0], &[]);
                            reply(&mut s, bridge, 3, 0x81, &[0, 32], &[0, 32, 0x0f, 0xa0]);
                        }
                    }
                    finished(&mut s);
                },
                |mut s| {
                    assert_eq!(s.key_access(), KeyAccess::Unknown);
                    s.verify(light()).unwrap();
                    let result = s.apply(KEY_LIGHT, Setting::Temperature(4000));
                    assert_eq!(result.is_ok(), !busy && !changed);
                    if busy {
                        assert_eq!(
                            result.unwrap_err().to_string(),
                            KeyAccess::Busy.warning().unwrap()
                        );
                    }
                    assert!(s.owner.is_none());
                },
            );
        }
    }
}

#[test]
fn key_light_never_rounds_away_a_nonzero_chroma_or_an_over_limit_white_channel() {
    for (white, raw) in [(true, 1), (false, 39)] {
        exchange(
            true,
            move |mut s| {
                key_identity(&mut s, true, &MAC);
                reply(&mut s, true, 0, 0xc9, &[], &[0; 8]);
                if white {
                    reply(&mut s, true, 15, 0x84, &[0, 0], &[0, 0, raw]);
                } else {
                    reply(&mut s, true, 3, 0x83, &[0, 32, 0], &[0, 32, raw]);
                }
                finished(&mut s);
            },
            |mut s| {
                s.verify(light()).unwrap();
                let change = if white {
                    Setting::White(16)
                } else {
                    Setting::Chroma(1)
                };
                assert!(
                    s.apply(KEY_LIGHT, change)
                        .unwrap_err()
                        .to_string()
                        .contains("15%")
                );
            },
        );
    }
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
fn panel_temperature_preserves_the_actual_reading_without_guessing_an_editable_range() {
    for (pid, kelvin, editable) in [
        (0x30d, 2800u16, true),
        (0x30f, 2800, false),
        (0x30f, 3000, true),
        (0x30f, 6500, true),
        (0x30f, 7000, true),
        (0x30d, 7000, false),
    ] {
        exchange(
            false,
            move |mut stream| {
                let [hi, lo] = kelvin.to_be_bytes();
                let temperature = [0, 32, hi, lo];
                for (class, op, reply) in [
                    (15, 0x84, &[0, 0, 0][..]),
                    (0, 0x84, &[0, 0, 1, 0]),
                    (3, 0x81, &temperature),
                    (3, 0x83, &[0, 32, 255]),
                    (15, 0x81, &[0, 1]),
                    (15, 0x82, &[0, 0, 1, 0, 0, 1, 12, 34, 56]),
                ] {
                    assert_eq!(&frame(&stream)[6..8], &[class, op]);
                    stream.write_all(&variable(class, op, reply)).unwrap();
                }
                if !editable {
                    assert_eq!(&frame(&stream)[6..10], &[3, 0x81, 0, 32]);
                    stream.write_all(&variable(3, 0x81, &temperature)).unwrap();
                }
                assert_eq!(stream.read(&mut [0]).unwrap(), 0, "no setting write");
            },
            |mut s| {
                let c = s.read(pid).unwrap();
                assert_eq!(c.reported_temperature, Some(kelvin));
                assert_eq!(c.temperature, editable.then_some(kelvin));
                assert_eq!((c.kind, c.white, c.power), (Some(0), Some(100), Some(true)));
                if !editable {
                    let error = s.apply(pid, Setting::Temperature(3000)).unwrap_err();
                    assert!(error.to_string().contains("temperature range"));
                }
            },
        );
    }
}

#[test]
fn switching_to_chroma_cancels_a_pending_white_light_edit() {
    for pid in 0x30d..=0x30f {
        for setting in [Setting::Temperature(4100), Setting::White(70)] {
            exchange(
                false,
                move |mut stream| {
                    let (op, input, value) = if matches!(setting, Setting::White(_)) {
                        (0x83, &[0, 32, 0][..], &[0, 32, 90][..])
                    } else {
                        (0x81, &[0, 32][..], &[0, 32, 15, 160][..])
                    };
                    let q = frame(&stream);
                    assert_eq!(&q[6..8], &[3, op]);
                    assert_eq!(&q[8..q.len() - 2], input);
                    stream.write_all(&variable(3, op, value)).unwrap();
                    assert_eq!(&frame(&stream)[6..8], &[0, 0x84]);
                    stream.write_all(&variable(0, 0x84, &[0, 0, 1, 1])).unwrap();
                    assert_eq!(stream.read(&mut [0]).unwrap(), 0, "stale white write");
                },
                move |mut s| {
                    let err = s.apply(pid, setting).unwrap_err();
                    assert_eq!(
                        err.to_string(),
                        "Read lighting again before making this change."
                    );
                },
            );
        }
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
                    s.write_all(&variable(0, 0x84, &[0, 0, 1, 0])).unwrap();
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
fn room_permissions_expire_on_forget_and_first_add_but_survive_new_addresses() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("lights.json");
    let empty = Lights::default();
    let l = light();
    let mut first = Lights::default();
    first.remember(l);
    let mut next = first.clone();
    let moved = Light {
        ip: Ipv4Addr::new(192, 168, 4, 60),
        ..l
    };
    next.remember(moved);
    next.rename(moved, "Desk")?;
    let mut revoked = Vec::new();
    let mut revoke = |l| {
        revoked.push(l);
        Ok(())
    };
    inventory::save_after_at(&path, &first, &empty, &mut revoke)?;
    inventory::save_after_at(&path, &next, &first, &mut revoke)?;
    assert!(inventory::save_after_at(&path, &empty, &first, &mut revoke).is_err());
    assert!(
        inventory::save_after_at(&path, &empty, &next, |_| anyhow::bail!(
            "preferences unavailable"
        ))
        .is_err()
    );
    assert_eq!(load_at(&path)?, next);
    inventory::save_after_at(&path, &empty, &next, &mut revoke)?;
    assert_eq!(revoked, [l, moved]);
    assert!(load_at(&path)?.is_empty());
    Ok(())
}

#[test]
fn saving_lights_refuses_stale_or_unreadable_lists() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("settings/lights.json");
    let mut first = Lights::default();
    first.remember(light());
    save_at(&path, &first, &Lights::default())?;
    let mut replacement = light();
    replacement.ip = Ipv4Addr::new(192, 168, 4, 77);
    let mut second = first.clone();
    second.remember(replacement);
    save_at(&path, &second, &first)?;
    assert!(save_at(&path, &Lights::default(), &first).is_err());
    assert_eq!(*load_at(&path)?, [replacement]);
    std::fs::write(&path, b"incomplete")?;
    assert!(save_at(&path, &Lights::default(), &second).is_err());
    assert_eq!(std::fs::read(path)?, b"incomplete");
    Ok(())
}

#[test]
fn local_labels_survive_address_changes_and_cannot_identify_or_merge_two_units() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("lights.json");
    let a = light();
    let b = Light {
        mac: [0x22, 0, 0, 0, MAC[4], MAC[5]],
        ip: Ipv4Addr::new(192, 168, 4, 13),
        ..a
    };
    let moved = Light {
        ip: Ipv4Addr::new(192, 168, 4, 15),
        ..a
    };
    std::fs::write(&path, serde_json::to_vec(&[a, b])?)?;
    let old = load_at(&path)?;
    assert_eq!(old.label(a), a.name());
    let mut labeled = old.clone();
    labeled.rename(a, "   Desk   ")?;
    labeled.rename(b, "Desk")?;
    assert_ne!(labeled.title(a), labeled.title(b));
    save_at(&path, &labeled, &old)?;
    assert!(save_at(&path, &old, &old).is_err());
    let mut current = load_at(&path)?;
    assert_eq!(current, labeled);
    current.remember(moved);
    assert_eq!(current.len(), 2);
    assert_eq!(current.alias(moved), Some("Desk"));
    assert!(current.rename(a, "stale").is_err());
    for invalid in ["\u{202e}spoof", "title\nnext", &"x".repeat(49)] {
        assert!(current.rename(moved, invalid).is_err());
    }
    current.rename(moved, "右")?;
    current.rename(b, "")?;
    save_at(&path, &current, &labeled)?;
    let mut restored = load_at(&path)?;
    assert_eq!(restored.alias(moved), Some("右"));
    assert_eq!(restored.alias(b), None);
    restored.forget(moved);
    restored.remember(a);
    assert_eq!(restored.alias(a), None);
    std::fs::write(&path, serde_json::to_vec(&[a, moved])?)?;
    assert!(load_at(&path).is_err());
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
                    reply(0, 0x84, &[], &[0, 0, 1, 1]);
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
fn white_only_or_unknown_fixed_mode_never_authorizes_a_setting_or_override() {
    for pid in [0x310, 0x316, 0x317] {
        for kind in [0, 3] {
            let target = Light { pid, ..light() };
            exchange(
                false,
                move |mut stream| {
                    let mode = [0, 0, 1, kind];
                    let mut reply = |class, op, data: &[u8]| {
                        assert!(op >= 0x80);
                        assert_eq!(&frame(&stream)[6..8], &[class, op]);
                        stream.write_all(&variable(class, op, data)).unwrap();
                    };
                    reply(0x12, 0x8d, &pid.to_be_bytes());
                    reply(0x12, 0x89, &MAC);
                    reply(0, 0xca, &[10, 11, 12, 13, 14, 15]);
                    reply(0, 0x84, &mode);
                    reply(0, 0x84, &mode);
                    if pid != 0x310 {
                        reply(0x14, 0x80, &[1, 0]);
                    }
                    reply(15, 0x84, &[0, 0, 140]);
                    reply(0, 0x84, &mode);
                    reply(15, 0x81, &[0, 1]);
                    reply(15, 0x82, &[0, 0, 1, 0, 0, 1, 12, 34, 56]);
                    reply(0, 0x84, &mode);
                    assert_eq!(stream.read(&mut [0]).unwrap(), 0);
                },
                |mut session| {
                    assert!(session.acquire(target, || Ok(())).is_err());
                    assert_eq!(session.owner, None);
                    assert!(session.apply(pid, Setting::ColorMode(1)).is_err());
                    assert!(session.apply(pid, Setting::Power(false)).is_err());
                    assert!(session.apply(pid, Setting::Chroma(20)).is_err());
                    let fx = session.effects(pid).unwrap();
                    let next = crate::catalog::Value::Effect(1, [2, 3, 4]);
                    assert!(session.apply(pid, Setting::Effect(fx, next)).is_err());
                },
            );
        }
    }
}

#[test]
fn aether_binary_switch_requires_an_observed_binary_mode_and_preserves_power() {
    for pid in 0x30d..=0x30f {
        exchange(
            false,
            |mut stream| {
                for (op, payload, reply) in [
                    (0x84, &[][..], &[0, 0, 0, 2][..]),
                    (0x84, &[], &[0, 0, 0, 0]),
                    (4, &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0], &[]),
                    (0x84, &[], &[0, 0, 0, 1]),
                ] {
                    let f = frame(&stream);
                    assert_eq!(f[6..8], [0, op]);
                    assert_eq!(&f[8..f.len() - 2], payload);
                    stream.write_all(&variable(0, op, reply)).unwrap();
                }
            },
            |mut s| {
                assert!(s.apply(pid, Setting::ColorMode(1)).is_err());
                s.apply(pid, Setting::ColorMode(1)).unwrap();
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
            assert_eq!(s.acquire(target, || Ok(())).unwrap(), owner);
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

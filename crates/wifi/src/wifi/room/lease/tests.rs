use super::*;
use crate::{
    activity::Activity,
    wifi::tests::{MAC, exchange, frame, variable},
};
use std::io::{Read, Write};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Finish {
    Quit,
    LockOrSleep,
    DisplayThenLock,
    IdleThenWake,
    Shutdown,
    ShutdownDisabled,
    AlreadyOff,
    IdleThenShutdown,
    OtherOwner,
    NormalMode,
    ChangedIdentity,
    Ignored,
}

fn script(mut socket: TcpStream, finish: Finish) {
    use Finish::*;
    let mut reply = |class, op, request: &[u8], data: &[u8]| {
        let packet = frame(&socket);
        assert_eq!(packet[6..8], [class, op], "{finish:?}");
        assert_eq!(&packet[8..packet.len() - 2], request, "{finish:?}");
        socket.write_all(&variable(class, op, data)).unwrap();
    };
    let mut active = [
        3,
        0,
        u8::from(finish != AlreadyOff),
        2,
        10,
        11,
        12,
        13,
        14,
        15,
    ];
    let mut normal = [0, 0, active[2], 2];
    let release = [0, 255, 255, 255, 0, 0, 0, 0, 0, 0];
    let off = [0, 255, 0, 255, 0, 0, 0, 0, 0, 0];
    fn identity(reply: &mut impl FnMut(u8, u8, &[u8], &[u8]), mac: &[u8]) {
        reply(18, 0x8d, &[], &[3, 22]);
        reply(18, 0x89, &[], mac);
    }
    identity(&mut reply, &MAC);
    reply(0, 0xca, &[], &active[4..]);
    reply(0, 0x84, &[], &normal);
    reply(0, 4, &[3, 0, 255, 2, 10, 11, 12, 13, 14, 15], &[]);
    reply(0, 0x84, &[], &active);

    if matches!(finish, DisplayThenLock | IdleThenShutdown | IdleThenWake) {
        identity(&mut reply, &MAC);
        reply(0, 0x84, &[], &active);
        active[2] = 0;
        reply(0, 4, &active, &[]);
        reply(0, 0x84, &[], &active);
        if finish == IdleThenWake {
            identity(&mut reply, &MAC);
            reply(0, 0x84, &[], &active);
        }
        if finish != IdleThenShutdown {
            identity(&mut reply, &MAC);
            reply(0, 0x84, &[], &active);
            active[2] = 1;
            reply(0, 4, &active, &[]);
            reply(0, 0x84, &[], &active);
            if finish == IdleThenWake {
                reply(0, 0x84, &[], &active);
            }
        } else {
            normal[2] = 0;
        }
    }
    if finish == ChangedIdentity {
        identity(&mut reply, &[92; 6]);
    } else {
        identity(&mut reply, &MAC);
        if finish == OtherOwner {
            active[9] = 99;
        }
        reply(
            0,
            0x84,
            &[],
            if finish == NormalMode {
                &normal
            } else {
                &active
            },
        );
        if matches!(finish, Shutdown | Ignored) {
            reply(0, 4, &off, &[]);
            if finish == Shutdown {
                normal[2] = 0;
                reply(0, 0x84, &[], &normal);
            } else {
                // No second power-off, even if it was ignored.
                reply(0, 0x84, &[], &active);
                identity(&mut reply, &MAC);
                reply(0, 0x84, &[], &active);
            }
        }
        if !matches!(finish, OtherOwner | NormalMode | Shutdown) {
            reply(0, 4, &release, &[]);
            reply(0, 0x84, &[], &normal);
        }
    }
    assert_eq!(socket.read(&mut [0]).unwrap(), 0, "{finish:?}");
}

#[test]
fn shutdown_is_separate_from_idle_display_sleep_lock_and_quit() {
    use Finish::*;
    for finish in [
        Quit,
        LockOrSleep,
        DisplayThenLock,
        IdleThenWake,
        Shutdown,
        ShutdownDisabled,
        AlreadyOff,
        IdleThenShutdown,
        OtherOwner,
        NormalMode,
        ChangedIdentity,
        Ignored,
    ] {
        exchange(
            false,
            move |s| script(s, finish),
            move |channel| {
                let sink = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
                let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
                socket.connect(sink.local_addr().unwrap()).unwrap();
                let options = Options {
                    shutdown: finish != ShutdownDisabled,
                    idle: true,
                    minutes: 5,
                    display: true,
                    ..Default::default()
                };
                let mut out = Output {
                    light: Light {
                        pid: 0x316,
                        ip: Ipv4Addr::LOCALHOST,
                        mac: MAC,
                    },
                    lease: Lease::simulated(options),
                    channel,
                    socket,
                    options,
                    link: Arc::default(),
                    suspended: None,
                };
                let result = with_override(&mut out, |out| {
                    if matches!(finish, DisplayThenLock | IdleThenShutdown | IdleThenWake) {
                        let display = finish == DisplayThenLock;
                        let paused = out.reconcile_with(|| Activity {
                            idle: Some(Duration::from_secs(if display { 1 } else { 300 })),
                            display_off: Some(display),
                            ..Default::default()
                        })?;
                        assert!(!paused.power);
                        assert_eq!(out.suspended, Some(2));
                        assert!(out.lease.active());
                    }
                    if finish == IdleThenWake {
                        assert!(
                            out.reconcile_with(|| Activity {
                                idle: Some(Duration::from_secs(1)),
                                display_off: Some(false),
                                ..Default::default()
                            })?
                            .power
                        );
                        assert!(out.suspended.is_none());
                    }
                    match finish {
                        Quit | IdleThenWake => out.lease.consent.stop(),
                        LockOrSleep | DisplayThenLock => out.lease.interrupt(End::Inactive),
                        _ => out.lease.interrupt(End::Shutdown),
                    }
                    assert!(out.transmit(&[1, 2, 3]).is_err());
                    Ok(())
                });
                assert_eq!(
                    result.is_err(),
                    matches!(finish, OtherOwner | ChangedIdentity | Ignored),
                    "{finish:?} {result:?}"
                );
                sink.set_nonblocking(true).unwrap();
                assert_eq!(
                    sink.recv(&mut [0; 32]).unwrap_err().kind(),
                    std::io::ErrorKind::WouldBlock
                );
            },
        );
    }
}

#[test]
fn old_room_settings_and_a_saved_shutdown_choice_never_start_an_override() {
    let old: Options = serde_json::from_str(r#"{"idle":true,"minutes":5}"#).unwrap();
    assert!(!old.shutdown);
    let saved = Options {
        shutdown: true,
        ..old
    };
    let restored: Options = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
    assert_eq!(restored, saved);
    assert!(Lease::open(Consent::new(restored), Wake::default()).is_err());
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Acquire,
    Power,
    Color,
    White,
    Chroma,
    Temperature,
    Effect,
    OtherOwner,
    ColorLost,
    Idle,
    Disabled,
    Stopped,
}

#[test]
fn cancelling_shutdown_restores_only_the_bar_we_temporarily_switched_off() {
    let options = Options {
        shutdown: true,
        display: true,
        ..Default::default()
    };
    for (suspended, kind, restore) in [(Some(1), 1, true), (Some(1), 2, false), (None, 1, false)] {
        for stop in [false, true] {
            let lease = Lease::simulated(options);
            lease.interrupt(End::Shutdown);
            let approval = lease.consent.clone();
            let owner = [10, 11, 12, 13, 14, 15];
            exchange(
                false,
                move |mut socket| {
                    let mut mode = [3, 0, 0, kind, 10, 11, 12, 13, 14, 15];
                    let mut reply = |class, op, expected: &[u8], value: &[u8], revoke: bool| {
                        let packet = frame(&socket);
                        assert_eq!(packet[6..8], [class, op]);
                        assert_eq!(&packet[8..packet.len() - 2], expected);
                        if revoke {
                            if stop {
                                approval.stop();
                            } else {
                                approval.set_shutdown(false);
                            }
                        }
                        socket.write_all(&variable(class, op, value)).unwrap();
                    };
                    reply(18, 0x8d, &[], &[3, 22], false);
                    reply(18, 0x89, &[], &MAC, false);
                    reply(0, 0x84, &[], &mode, true);
                    if restore {
                        mode[2] = 1;
                        reply(0, 4, &mode, &[], false);
                        reply(0, 0x84, &[], &mode, false);
                        reply(18, 0x8d, &[], &[3, 22], false);
                        reply(18, 0x89, &[], &MAC, false);
                        reply(0, 0x84, &[], &mode, false);
                    }
                    reply(0, 4, &[0, 255, 255, 255, 0, 0, 0, 0, 0, 0], &[], false);
                    reply(0, 0x84, &[], &[0, 0, mode[2], kind], false);
                    assert_eq!(socket.read(&mut [0]).unwrap(), 0);
                },
                move |mut channel| {
                    channel.owner = Some(owner);
                    let mut out = Output {
                        light: Light {
                            pid: 0x316,
                            ip: Ipv4Addr::LOCALHOST,
                            mac: MAC,
                        },
                        lease,
                        channel,
                        socket: UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
                        options,
                        link: Arc::default(),
                        suspended,
                    };
                    assert!(out.lease.power_off(0x316, options));
                    out.release(true).unwrap();
                    assert_eq!(out.channel.owner, None);
                },
            );
        }
    }
}

// Pause the last mode reply until the UI has withdrawn its grant. A status
// check made only at the start of a request misses this ordering.
fn withdraw(mut socket: TcpStream, pending: Pending, pid: u16, approval: Consent) {
    use Pending::*;
    let mut reply = |class, op, data: &[u8]| {
        let packet = frame(&socket);
        assert_eq!(packet[6..8], [class, op], "{pending:?}");
        assert!(op >= 128);
        socket.write_all(&variable(class, op, data)).unwrap();
    };
    let mut active = [3, 0, 1, 1, 10, 11, 12, 13, 14, 15];
    let free = [0, 0, 1, 1];
    match pending {
        Acquire | Idle | Disabled | Stopped => {
            reply(18, 0x8d, &pid.to_be_bytes());
            reply(18, 0x89, &MAC);
            if pending == Acquire {
                reply(0, 0xca, &active[4..]);
            }
        }
        White => {
            active[3] = 0;
            reply(3, 0x83, &[0, 32, 90]);
        }
        Chroma => reply(15, 0x84, &[0, 0, 90]),
        Temperature => {
            active[3] = 0;
            reply(3, 0x81, &[0, 32, 15, 160]);
        }
        Effect | ColorLost | OtherOwner => {
            for initial in [true, false] {
                reply(15, 0x81, &[5, 1, 3]);
                reply(15, 0x82, &[0, 5, 3, 0, 0, 0]);
                if initial {
                    reply(0, 0x84, &active);
                }
            }
        }
        Power => active[2] = 0,
        Color => {}
    }
    assert_eq!(&frame(&socket)[6..8], &[0, 0x84]);
    match pending {
        Disabled => approval.set_shutdown(false),
        OtherOwner => active[9] = 99,
        ColorLost => active[3] = 0,
        _ => approval.stop(),
    }
    let mode = if pending == Acquire {
        &free[..]
    } else {
        &active
    };
    socket.write_all(&variable(0, 0x84, mode)).unwrap();
    if matches!(pending, Disabled | Stopped) {
        let packet = frame(&socket);
        assert_eq!(
            &packet[6..packet.len() - 2],
            &[0, 4, 0, 255, 255, 255, 0, 0, 0, 0, 0, 0]
        );
        socket.write_all(&variable(0, 4, &[])).unwrap();
        assert_eq!(&frame(&socket)[6..8], &[0, 0x84]);
        socket.write_all(&variable(0, 0x84, &free)).unwrap();
    }
    assert_eq!(socket.read(&mut [0]).unwrap(), 0, "{pending:?}");
}

#[test]
fn withdrawing_during_the_last_read_allows_only_ordinary_handback() {
    use Pending::*;
    for pending in [
        Acquire,
        Power,
        Color,
        White,
        Chroma,
        Temperature,
        Effect,
        OtherOwner,
        ColorLost,
        Idle,
        Disabled,
        Stopped,
    ] {
        let pid = if matches!(pending, Power | Idle | Disabled | Stopped) {
            0x316
        } else {
            0x30d
        };
        let options = Options {
            shutdown: true,
            display: true,
            ..Default::default()
        };
        let lease = Lease::simulated(options);
        let approval = lease.consent.clone();
        exchange(
            false,
            move |s| withdraw(s, pending, pid, approval),
            move |channel| {
                let mut out = Output {
                    light: Light {
                        pid,
                        ip: Ipv4Addr::LOCALHOST,
                        mac: MAC,
                    },
                    lease,
                    channel,
                    socket: UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
                    options,
                    link: Arc::default(),
                    suspended: None,
                };
                if pending == Acquire {
                    assert!(with_override(&mut out, |_| panic!()).is_err());
                    assert!(out.channel.owner.is_none());
                    return;
                }
                out.channel.owner = Some([10, 11, 12, 13, 14, 15]);
                let setting = match pending {
                    Disabled | Stopped => {
                        out.lease.interrupt(End::Shutdown);
                        assert!(out.lease.power_off(pid, options));
                        out.release(true).unwrap();
                        assert!(out.channel.owner.is_none());
                        return;
                    }
                    Idle => {
                        let result = out.reconcile_with(|| Activity {
                            display_off: Some(true),
                            ..Default::default()
                        });
                        assert!(result.is_err());
                        assert!(out.suspended.is_none());
                        return;
                    }
                    Power => {
                        out.suspended = Some(1);
                        Setting::Power(true)
                    }
                    Color => Setting::ColorMode(0),
                    White => Setting::White(80),
                    Chroma => Setting::Chroma(70),
                    Temperature => Setting::Temperature(4100),
                    Effect | OtherOwner | ColorLost => Setting::Effect(
                        out.channel.effects(pid).unwrap(),
                        crate::catalog::Value::Effect(1, [1, 2, 3]),
                    ),
                    Acquire => unreachable!(),
                };
                let err = Player::default()
                    .action(&mut out, Action::Set(setting))
                    .unwrap_err();
                if pending == Power {
                    assert_eq!(out.suspended, Some(1));
                }
                if !matches!(pending, OtherOwner | ColorLost) {
                    assert_eq!(err.to_string(), "Desktop control of this light ended.");
                }
            },
        );
    }
}

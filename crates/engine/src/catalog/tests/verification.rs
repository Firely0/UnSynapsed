use super::*;

#[test]
fn oled_settings_follow_physical_route_and_confirm_changes() -> Result<()> {
    use oled::Setting::*;
    for pid in [0x2b3, 0x2b4, 0x568] {
        let mut sim = Simulated::default();
        sim.values.insert((23, Saver.op(), 0, 0), vec![0, 1]);
        let writes = sim.writes.clone();
        let mut l = Link {
            pid,
            io: Box::new(sim),
        };
        let rx = pid == 0x568;
        assert_eq!(oled::controls(pid).count(), if rx { 5 } else { 6 });
        for (s, v) in [
            (Active, 3),
            (Brightness, 30),
            (Dim, 0),
            (Home, 4),
            (Saver, 3),
            (Warning, 0),
        ] {
            let c = Control::Oled(s);
            if rx && s == Warning {
                assert!(c.read(&mut l).is_err());
                continue;
            }
            let before_read = writes.borrow().len();
            let old = c.read(&mut l)?;
            assert_eq!(writes.borrow().len(), before_read);
            if s == Saver {
                assert_eq!(old, Value::Oled(Saver, 0));
            }
            let next = Value::Oled(s, v);
            assert!(saved::compatible(pid, next, old, c));
            assert!(c.change(&mut l, old, Value::Oled(s, 144)).is_err());
            c.change(&mut l, old, next)?;
            assert_eq!(c.read(&mut l)?, next);
            assert!(c.change(&mut l, old, next).is_err());
            assert_eq!(writes.borrow().len(), before_read + 1);
            let bytes = writes.borrow()[before_read].clone();
            assert_eq!(&bytes[..3], &[31, 23, s.op()]);
            match s {
                Active if !rx => assert_eq!(&bytes[3..], &[3, 3]),
                Saver => assert_eq!(&bytes[3..], &[1, 2]),
                _ => assert_eq!(&bytes[3..], &[v]),
            }
        }
    }
    for pid in [0x2b5, 0x567, 0x56c] {
        assert_eq!(oled::controls(pid).count(), 0);
    }
    assert!(Active.decode(0x2b4, &[2, 1]).is_err());
    assert!(Active.decode(0x2b4, &[1]).is_err());
    assert!(Brightness.decode(0x2b4, &[20]).is_ok());
    assert!(Brightness.decode(0x568, &[20]).is_err());
    Ok(())
}

#[test]
fn writes_use_the_exact_selector_for_each_model() {
    let check = |pid, control: Control, new, expected: &[&[u8]]| {
        assert!(PRODUCTS[&pid].controls.contains(&control));
        let sim = Simulated::default();
        let writes = sim.writes.clone();
        let mut l = Link {
            pid,
            io: Box::new(sim),
        };
        let old = control.read(&mut l).unwrap();
        control.change(&mut l, old, new).unwrap();
        assert_eq!(writes.borrow().as_slice(), expected);
    };
    for pid in [0xb8, 0xe0] {
        for kind in [
            power::Chemistry::NickelMetalHydride,
            power::Chemistry::Lithium,
        ] {
            check(
                pid,
                Control::DischargeCurve,
                Value::Chemistry(kind),
                &[&[31, 7, 0x14, kind as u8]],
            );
        }
    }
    check(
        0xc3,
        Control::Indicator(255),
        Value::Indicator(2),
        &[&[255, 7, 0x10, 2]],
    );
    for pid in [0x75, 0xa22] {
        check(
            pid,
            Control::Threshold(0),
            Value::Threshold(power::threshold_raw(pid, 25).unwrap()),
            &[&[0, 7, 1, power::threshold_raw(pid, 25).unwrap()]],
        );
    }
    for (pid, tx) in [(0x68, 31), (0x69, 0)] {
        for z in [22, 23] {
            check(
                pid,
                Control::FluxIndicator(z),
                Value::Toggle(true),
                &[&[tx, 15, 4, 1, z, 255]],
            );
        }
        check(
            pid,
            Control::FluxColor,
            Value::Effect(1, [255, 192, 0]),
            &[&[tx, 15, 2, 0, 22, 1, 0, 0, 1, 255, 192, 0]],
        );
    }
    for p in PRODUCTS.values() {
        for &control in &p.controls {
            if let Control::Handedness(tx) = control {
                check(p.pid, control, Value::Toggle(true), &[&[tx, 0, 0x33, 1]]);
            }
        }
    }
    for pid in [0x46, 0x63, 0x69, 0x74, 0x93, 0xa22] {
        check(
            pid,
            Control::Polling(0),
            Value::Polling(125),
            &[&[0, 0, 5, 8]],
        );
    }
    check(
        0xea,
        Control::ProfilePolling(polling::Profile::new(0xeb, 0x1f).unwrap()),
        Value::Polling(125),
        &[&[0x1f, 0, 14, 1, 8]],
    );
    check(
        0x28e,
        Control::Brightness {
            tx: 0x1f,
            extended: false,
            zone: 5,
        },
        Value::Brightness(90),
        &[&[0x1f, 3, 3, 1, 5, 90]],
    );
    check(
        0x250,
        Control::Brightness {
            tx: 0x1f,
            extended: true,
            zone: 0,
        },
        Value::Brightness(90),
        &[&[0x1f, 15, 4, 1, 0, 90]],
    );
    for (pid, tx) in [(708, 0x1f), (706, 0x9f), (717, 0x1f), (730, 0x9f)] {
        check(
            pid,
            Control::FunctionRow { selector: None, tx },
            Value::Toggle(true),
            &[&[tx, 2, 0x28, 1]],
        );
    }
    for pid in [709, 710, 711, 736, 737] {
        let slot = u8::from(pid >= 736);
        check(
            pid,
            Control::FunctionRow {
                selector: Some(slot),
                tx: 0xff,
            },
            Value::Toggle(false),
            &[&[0xff, 2, 6, slot, 1]],
        );
        if pid != 709 {
            check(
                pid,
                Control::BladeGame,
                Value::Toggle(true),
                &[&[0xff, 0, 8, 1, 0, 0, 0]],
            );
        }
    }
    check(
        0x2d1,
        Control::GameMode { live: true },
        Value::Toggle(true),
        &[&[0x1f, 3, 0, 0, 8, 1]],
    );
    check(
        0x207,
        Control::ProfileLed { number: 1, led: 14 },
        Value::Toggle(true),
        &[&[0xff, 3, 0, 1, 14, 1]],
    );
    check(
        0x22b,
        Control::ProfileLed { number: 1, led: 12 },
        Value::Toggle(true),
        &[&[0xff, 3, 0, 1, 12, 1]],
    );
    check(
        0x26b,
        Control::SwitchOptimization,
        Value::SwitchOptimization(true),
        &[&[0x1f, 2, 2, 0, 0, 0, 0], &[0x1f, 2, 0x15, 1, 0, 0, 0, 0]],
    );
    check(
        0xbf,
        Control::ReceiverLeds,
        Value::ReceiverLeds([0, 2, 4]),
        &[&[0x1f, 7, 0x15, 0, 2, 4]],
    );
    check(
        0x59,
        Control::Brightness {
            tx: 0x3f,
            extended: true,
            zone: 17,
        },
        Value::Brightness(132),
        &[&[0x3f, 15, 4, 1, 17, 132]],
    );
    check(
        0x99,
        Control::Brightness {
            tx: 0x1f,
            extended: true,
            zone: 0,
        },
        Value::Brightness(201),
        &[&[0x1f, 15, 4, 1, 0, 201]],
    );
    check(
        0xa7,
        Control::Brightness {
            tx: 0x1f,
            extended: true,
            zone: 4,
        },
        Value::Brightness(14),
        &[&[0x1f, 15, 4, 1, 4, 14]],
    );
    check(
        0x257,
        Control::GameMode { live: false },
        Value::Toggle(true),
        &[&[0xff, 3, 0, 1, 8, 1]],
    );
    check(
        0x26b,
        Control::GameMode { live: true },
        Value::Toggle(true),
        &[&[0x1f, 3, 0, 0, 8, 1]],
    );
    check(
        0x20f,
        Control::BladeLogo { inverted: true },
        Value::Toggle(false),
        &[&[0xff, 3, 0, 1, 4, 1]],
    );
    check(
        0x2e0,
        Control::BladeBrightness,
        Value::Brightness(255),
        &[&[0x1f, 3, 3, 1, 5, 255]],
    );
    check(
        0x20f,
        Control::BladeBrightness,
        Value::Brightness(255),
        &[&[0xff, 14, 4, 1, 255]],
    );
    check(
        0x99,
        Control::FreeSpin,
        Value::Toggle(true),
        &[&[0x1f, 2, 0x14, 1, 1]],
    );
    check(
        0x99,
        Control::Acceleration,
        Value::Toggle(true),
        &[&[0x1f, 2, 0x16, 1, 1]],
    );
    check(
        0x99,
        Control::SmartReel,
        Value::Toggle(true),
        &[&[0x1f, 2, 0x17, 1, 1]],
    );
    check(
        0xaa,
        Control::Sleep(0x1f),
        Value::Sleep(900),
        &[&[0x1f, 7, 3, 3, 132]],
    );
    check(
        0xaa,
        Control::Threshold(0xff),
        Value::Threshold(64),
        &[&[0xff, 7, 1, 64]],
    );
    check(
        0xa8,
        Control::Threshold(0x1f),
        Value::Threshold(255),
        &[&[0x1f, 7, 1, 255]],
    );
    check(
        0xb4,
        Control::Threshold(0x1f),
        Value::Threshold(77),
        &[&[0xff, 7, 1, 77]],
    );
    for pid in [0x86, 0x88] {
        check(
            pid,
            Control::Polling(0xff),
            Value::Polling(500),
            &[&[0x1f, 0, 5, 2]],
        );
    }
    check(
        0xc8,
        Control::Sleep(0x1f),
        Value::Sleep(15),
        &[&[0x1f, 7, 3, 0, 15]],
    );
    check(
        0xf1f,
        Control::Brightness {
            tx: 0x3f,
            extended: true,
            zone: 31,
        },
        Value::Brightness(12),
        &[&[0x3f, 15, 4, 1, 31, 12]],
    );
    check(
        0x91,
        Control::FastPolling {
            tx: 0x1f,
            max: 8000,
            store_tx: Some(0xff),
            query: polling::Query::Standard,
        },
        Value::Polling(4000),
        &[&[0x1f, 0, 0x40, 0, 2], &[0xff, 0, 0x40, 1, 2]],
    );
    check(
        0x2d5,
        Control::FastPolling {
            tx: 0x9f,
            max: 4000,
            store_tx: None,
            query: polling::Query::Standard,
        },
        Value::Polling(250),
        &[&[0x9f, 0, 0x40, 1, 32]],
    );
}

#[test]
fn reject_malformed_values_and_skip_storage_after_unverified_live_write() {
    let fast = Control::FastPolling {
        tx: 0x1f,
        max: 8000,
        store_tx: Some(0xff),
        query: polling::Query::Standard,
    };
    let mut sim = Simulated::default();
    sim.values.insert((7, 1, 0, 0), vec![64]);
    sim.values.insert((7, 0x15, 0, 0), vec![2, 3, 5]);
    sim.values.insert((2, 2, 0, 0), vec![0, 20, 0, 0]);
    sim.values.insert((7, 3, 0, 0), vec![0, 59]);
    sim.values.insert((3, 0, 1, 8), vec![1, 8, 2]);
    sim.values.insert((0, 0x40, 0, 0), vec![0]);
    sim.values.insert((0, 0x0e, 1, 0), vec![0, 1]);
    let writes = sim.writes.clone();
    let mut l = Link {
        pid: 0x91,
        io: Box::new(sim),
    };
    l.pid = 0xbf;
    assert!(Control::ReceiverLeds.read(&mut l).is_err());
    l.pid = 0x91;
    for control in [
        Control::SwitchOptimization,
        Control::Threshold(0xff),
        Control::Sleep(0x1f),
        Control::GameMode { live: false },
        Control::ProfilePolling(polling::Profile::new(0xeb, 0x1f).unwrap()),
        fast,
    ] {
        assert!(control.read(&mut l).is_err());
    }
    assert!(writes.borrow().is_empty());
    let sim = Simulated {
        ignore_write: true,
        ..Default::default()
    };
    let writes = sim.writes.clone();
    l.io = Box::new(sim);
    for (control, invalid) in [
        (Control::Sleep(0x1f), Value::Sleep(901)),
        (Control::Threshold(0xff), Value::Threshold(11)),
        (fast, Value::Polling(250)),
    ] {
        let old = control.read(&mut l).unwrap();
        assert!(control.change(&mut l, old, invalid).is_err());
    }
    let single = Control::Indicator(0xff);
    assert!(single.read(&mut l).is_err());
    l.pid = 0xb3;
    let old = single.read(&mut l).unwrap();
    assert!(single.change(&mut l, old, Value::Indicator(0)).is_err());
    assert!(writes.borrow().is_empty());
    l.pid = 0x91;
    assert!(
        fast.change(&mut l, Value::Polling(1000), Value::Polling(8000))
            .is_err()
    );
    assert_eq!(*writes.borrow(), vec![vec![0x1f, 0, 0x40, 0, 1]]);
}

#[test]
fn distinguish_check_failure_lost_ack_failed_read_and_reported_value() {
    use WriteEvidence::*;
    #[derive(Clone, Copy)]
    enum Stop {
        Preflight,
        Ack,
        Verify,
        Ignore,
        None,
    }
    struct Response(Simulated, Stop);
    impl crate::link::Transport for Response {
        fn send(&mut self, data: &[u8; 90]) -> Result<()> {
            self.0.send(data)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let sent = !self.0.writes.borrow().is_empty();
            let op = self.0.last[7];
            if matches!(
                (self.1, sent, op),
                (Stop::Preflight, false, 0x84) | (Stop::Ack, true, 4) | (Stop::Verify, true, 0x84)
            ) {
                bail!("Synthetic device timeout");
            }
            self.0.recv()
        }
    }
    let change = Change {
        pid: 0x0228,
        control: Control::Brightness {
            tx: 31,
            extended: true,
            zone: 5,
        },
        previous: Value::Brightness(127),
        next: Value::Brightness(56),
    };
    for (stop, evidence, count) in [
        (Stop::Preflight, Some(NotSent), 0),
        (Stop::Ack, None, 1),
        (Stop::Verify, Some(Sent), 1),
        (Stop::Ignore, Some(Different(change.previous)), 1),
        (Stop::None, None, 1),
    ] {
        let mut sim = Simulated {
            ignore_write: matches!(stop, Stop::Ignore),
            ..Simulated::default()
        };
        sim.values.insert((5, 4, 0, 0), vec![1]);
        sim.values.insert((15, 4, 1, 5), vec![1, 5, 127]);
        let writes = sim.writes.clone();
        let link = Link {
            pid: change.pid,
            io: Box::new(Response(sim, stop)),
        };
        let mut editor =
            Session::from_controls(link, vec![(change.control, change.previous)], Some(1));
        let mut seen = Some(Different(Value::Toggle(false)));
        let result = editor.apply_observed(change, &mut seen);
        assert_eq!(result.is_ok(), matches!(stop, Stop::None), "{result:?}");
        assert_eq!(writes.borrow().len(), count);
        assert_eq!(seen, evidence, "{result:?}");
    }
}

#[test]
fn shared_controls_check_values_and_read_back_each_change() {
    for pid in [
        0xa7, 0x67, 0x84, 0x257, 0x287, 0xc00, 0x25c, 0xc01, 0x99, 0x91, 0x9f, 0xb3, 0x26b, 0xf1f,
        0x2e0, 0x20f, 0xbf, 0x22b, 0x208, 0xa4, 0xe2, 0xea, 0x2eb, 0x2c2, 0x27b, 0xb00b, 0xf2c,
        0xf64, 0xf0e,
    ] {
        let p = &PRODUCTS[&pid];
        let mut l = fake(pid);
        let rows = simulated_controls(p, &mut l);
        assert!(!rows.is_empty());
        for (c, old) in rows {
            let old = old.unwrap();
            let new = match old {
                Value::WindowsMode(_) => unreachable!("Physical selector is read only"),
                Value::ReceiverQuality(level) => {
                    assert_eq!(level, 4);
                    assert!(c.read_only());
                    continue;
                }
                Value::Seiren(..) => {
                    unreachable!("Broadcaster controls tested on their own route")
                }
                Value::Oled(..) => {
                    unreachable!("OLED controls tested on their supported routes")
                }
                Value::HeadphoneEq(_)
                | Value::BandEq(_)
                | Value::MicEq(_)
                | Value::BluetoothEq(_)
                | Value::StoredEq(_)
                | Value::StoreEq(_)
                | Value::Cancellation { .. }
                | Value::MonitorLevel(_)
                | Value::AudioMode(_)
                | Value::GameOnly
                | Value::FullscreenOnly
                | Value::Processor(_)
                | Value::SpeakerEq(_)
                | Value::NommoEq(_)
                | Value::SoundbarEq(_)
                | Value::AudioEnhancement(_)
                | Value::Subwoofer(_)
                | Value::Headset(..) => {
                    unreachable!("USB audio only")
                }
                Value::ChargingLevels(_) => Value::ChargingLevels([100; 2]),
                Value::Socd(_) => Value::Socd(gamepad::Socd::First),
                Value::Deadzone(_) => Value::Deadzone(11),
                Value::Clutch(_) => Value::Clutch(80),
                Value::Motors(_) => Value::Motors([3; 4]),
                Value::UsbMode(_) => {
                    unreachable!("Mode restarts are checked on controller routes")
                }
                Value::Trigger(_) => unreachable!("Controller-only trigger"),
                Value::Stages { count, mut dpi, .. } => {
                    dpi[1] = if stages::check_pair(pid, [1250, 1550]).is_ok() {
                        [1250, 1550]
                    } else {
                        [1300; 2]
                    };
                    Value::Stages {
                        count,
                        active: 2,
                        dpi,
                    }
                }
                Value::LimitedBrightness(_) | Value::ChargeLevel(_) | Value::PowerMinutes(_) => {
                    unreachable!("Bluetooth-only")
                }
                Value::BoardLeds(_) | Value::BoardColor(_) => unreachable!("Mainboard only"),
                Value::Logo(_) => Value::Logo(system::Logo::Breathing),
                Value::Optimizer(mut s) => {
                    s.enabled = !s.enabled;
                    Value::Optimizer(s)
                }
                Value::VaporSleep { .. } => Value::VaporSleep {
                    mode: 1,
                    minutes: 0,
                },
                Value::StreamFirmware(_)
                | Value::StreamLevel(_)
                | Value::Haptics { .. }
                | Value::HapticProfile(_)
                | Value::NxpLight(_)
                | Value::Optics(_)
                | Value::Panel(_)
                | Value::Picture(_)
                | Value::Framing(_)
                | Value::Camera(_)
                | Value::MicrophoneVolume(_)
                | Value::Monitor(_) => unreachable!("USB feature fixture"),
                Value::Toggle(enabled) => Value::Toggle(!enabled),
                Value::Sleep(_)
                    if c == Control::SilenceTimeout
                        && power::silence_presets(pid) == Some(&power::CLIO_X_TIMEOUTS) =>
                {
                    Value::Sleep(1800)
                }
                Value::Sleep(_) => Value::Sleep(900),
                Value::Threshold(_) => Value::Threshold(13),
                Value::Chemistry(_) => Value::Chemistry(power::Chemistry::Lithium),
                Value::Indicator(_) => Value::Indicator(3),
                Value::ReceiverLeds(_) => Value::ReceiverLeds([0, 2, 4]),
                Value::Dynamic(_) => Value::Dynamic(advanced::Dynamic {
                    enabled: true,
                    mode: 2,
                    ..Default::default()
                }),
                Value::Rotation(..) => Value::Rotation(true, -22),
                Value::Tracking(_) => Value::Tracking(calibration::Distances::Standard(3)),
                Value::Mat(_) => {
                    use calibration::surfaces::{Mat, spec};
                    let s = spec(p.model).unwrap();
                    Value::Mat(
                        s.setting(&Mat {
                            landing: None,
                            key: s.mats[0].clone(),
                            level: 3,
                            sample: None,
                        })
                        .unwrap(),
                    )
                }
                Value::SurfaceTracking(_) => Value::SurfaceTracking(Some(4)),
                Value::WheelModes(_) => Value::WheelModes(scroll::Cycle {
                    active: 1,
                    enabled: 7,
                }),
                Value::SmartDimming(on, level) => Value::SmartDimming(!on, level),
                Value::WheelLevel(_) => Value::WheelLevel(4),
                Value::SwitchOptimization(on) => Value::SwitchOptimization(!on),
                Value::Dpi(..) => {
                    if stages::check_pair(pid, [1000, 1500]).is_ok() {
                        Value::Dpi(1000, 1500)
                    } else {
                        Value::Dpi(1000, 1000)
                    }
                }
                Value::Polling(_) => Value::Polling(125),
                Value::Battery(level, charging) => {
                    assert_eq!((level, charging), (100, Charge::Known(true)));
                    continue;
                }
                Value::EarbudLevels(_)
                | Value::Laptop(_)
                | Value::PerformanceMode(_)
                | Value::SystemFans(_)
                | Value::FanSpeed(_)
                | Value::Cooler(_)
                | Value::Vent(_)
                | Value::Ports(_)
                | Value::Pump(..)
                | Value::CoolingLights(..) => continue,
                Value::Brightness(_) => Value::Brightness(32),
                Value::Effect(..) | Value::Preset(_) => Value::Effect(3, [0; 3]),
            };
            assert!(!matches!(c, Control::Zone { zone: 3, .. }));
            assert!(p.controls.iter().any(|initial| initial.tab() == c.tab()));
            c.change(&mut l, old, new).unwrap();
            assert!(c.change(&mut l, old, new).is_err());
            assert_eq!(c.read(&mut l).unwrap(), new);
            let change = Change {
                pid,
                control: c,
                previous: old,
                next: new,
            };
            assert_eq!(
                change.readback(&simulated_controls(p, &mut l)),
                Readback::Confirmed,
                "{pid:04X} {c:?} {new:?}"
            );
        }
    }
}

#[test]
fn unrelated_or_unread_controls_cannot_be_written() {
    let control = Control::Dpi { tx: 31, max: 30000 };
    let previous = Value::Dpi(800, 800);
    let mut change = Change {
        pid: 0xa7,
        control,
        previous,
        next: Value::Dpi(1200, 1200),
    };
    let mut session = Session::from_controls(fake(0xa7), vec![], Some(1));
    assert!(session.apply(change).is_err());
    change.pid = 0xa8;
    session.0 = Some((fake(0xa7), vec![(control, previous)]));
    assert!(session.apply(change).is_err());
    let mut l = fake(0xa7);
    assert!(
        control
            .change(&mut l, previous, Value::Dpi(50000, 50000))
            .is_err()
    );
    assert_eq!(control.read(&mut l).unwrap(), previous);
}

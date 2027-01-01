use super::*;

#[test]
fn auto_pair_is_a_verified_receiver_switch_only() -> Result<()> {
    let pid = 0xcf;
    let c = Control::System(system::Field::AutoPair);
    assert_eq!(
        PRODUCTS
            .values()
            .filter(|p| p.controls.contains(&c))
            .map(|p| p.pid)
            .collect::<Vec<_>>(),
        [pid]
    );
    assert!(c.live_only());
    assert_eq!(c.tab_for(pid), "Customize");
    assert_eq!(saved::starting_value(pid, c), None);
    let (off, on) = (Value::Toggle(false), Value::Toggle(true));
    assert!(!saved::accepts(pid, c.label(), on));
    let io = Simulated::default();
    let log = io.writes.clone();
    let mut l = Link {
        pid,
        io: Box::new(io),
    };
    assert_eq!(c.read(&mut l)?, off);
    assert!(log.borrow().is_empty());
    c.change(&mut l, off, on)?;
    c.change(&mut l, on, off)?;
    assert_eq!(*log.borrow(), [vec![31, 0, 0x55, 1], vec![31, 0, 0x55, 0]]);
    l.pid = 0x9f;
    assert!(c.read(&mut l).is_err());
    assert!(c.change(&mut l, off, on).is_err());
    assert_eq!(log.borrow().len(), 2);
    l.pid = pid;
    let mut io = Simulated {
        ignore_write: true,
        ..Default::default()
    };
    io.values.insert((0, 0x55, 0, 0), vec![2]);
    l.io = Box::new(io);
    assert!(c.read(&mut l).is_err());
    l.io = Box::new(Simulated {
        ignore_write: true,
        ..Default::default()
    });
    assert!(c.change(&mut l, off, on).is_err());
    Ok(())
}

#[test]
fn keyboard_interface_follows_the_device_manifest_even_without_chroma_zones() {
    // Synapse products 542, 565, 567 and 606 specify claimInterface 2
    // for rzDevice25. Only the first and last have LED manifests.
    let interface = if cfg!(windows) { 2 } else { 1 };
    for pid in [0x21e, 0x235, 0x237, 0x25e] {
        let p = &PRODUCTS[&pid];
        assert_eq!(p.interface, Some(interface));
        assert_eq!(
            p.controls.iter().any(|c| matches!(c, Control::Chroma(_))),
            matches!(pid, 0x21e | 0x25e)
        );
    }
}

#[test]
fn protocol_25_routes_follow_the_usb_variant() {
    // Product-specific Synapse middleware declares interface numbers
    // independently for some keyboards. The dual-link keyboard address
    // belongs only to the receiver. BLE IDs never inherit either route.
    for (pid, interface, tx) in [
        (0x277, 2, 0x1f),
        (0x27b, 2, 0x9f),
        (0x2c4, 3, 0x1f),
        (0x2c2, 2, 0x9f),
        (0x2f4, 3, 0x1f),
        (0x2f5, 3, 0x9f),
    ] {
        let p = &PRODUCTS[&pid];
        assert_eq!(p.interface, Some(interface));
        assert!(p.controls.contains(&Control::Battery(tx)));
        assert!(
            p.controls.contains(&Control::Chroma(tx))
                || p.controls.contains(&Control::Brightness {
                    tx,
                    extended: true,
                    zone: 5
                })
        );
    }
    for pid in [0xe4, 0xec, 0x2c3, 0x2f6, 0xb006, 0xb008, 0xb00c] {
        assert!(PRODUCTS[&pid].interface.is_none());
    }
    for (pid, max) in [
        (0xdd, 45000),
        (0xe2, 50000),
        (0xe3, 50000),
        (0xea, 33000),
        (0xeb, 33000),
        (0xef, 50000),
        (0xf0, 50000),
        (0xb005, 33000),
        (0xb007, 33000),
    ] {
        let p = &PRODUCTS[&pid];
        assert_eq!(p.interface, Some(3));
        assert!(p.controls.contains(&Control::Dpi { tx: 0x1f, max }));
        assert!(p.controls.contains(&Control::Stages { tx: 0x1f, max }));
        assert_eq!(
            p.controls.iter().any(|c| c.rates().contains(&8000)),
            pid != 0xea
        );
    }
}

#[test]
fn battery_reports_preserve_the_keyboard_endpoint_and_validate_both_selectors() {
    struct Meter {
        tx: u8,
        receiver: Option<(u16, bool)>,
        reads: u8,
        moved: Option<u8>,
        sim: Simulated,
    }
    impl crate::link::Transport for Meter {
        fn paired_receiver(&self) -> Option<(u16, bool)> {
            self.receiver
        }
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            // Link retries an identical GET if the selector did not echo.
            if self.sim.last.as_slice() == b && self.sim.values[&key(b)].first() != Some(&0) {
                return self.sim.send(b);
            }
            let op = [0x84, 0x80][usize::from(self.reads)];
            assert_eq!(b[1], self.tx + self.reads);
            assert_eq!(b[5..10], [2, 7, op, 0, 0]);
            self.reads += 1;
            self.sim.send(b)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            if self.moved == Some(self.reads) {
                self.receiver = Some((crate::model::DOCK, false));
            }
            self.sim.recv()
        }
    }
    let meter = |pid, tx, receiver, moved, status, level| {
        let mut sim = Simulated::default();
        sim.values.insert((7, 4, 0, 0), status);
        sim.values.insert((7, 0, 0, 0), level);
        Link {
            pid,
            io: Box::new(Meter {
                tx,
                receiver,
                reads: 0,
                moved,
                sim,
            }),
        }
    };
    let charging = [
        Charge::Known(false),
        Charge::Known(true),
        Charge::Failed,
        Charge::ForeignObject,
        Charge::Fast,
        Charge::FullCurrent,
        Charge::Limited,
    ];
    for (pid, interface, tx) in [
        (0x75, 0, 0),
        (0xa22, 0, 0),
        (0x23e, 2, 0),
        (0xa23, 2, 0),
        (0x2cc, 3, 0),
        (0x2c9, 2, 0x80),
        (0x2da, 2, 0x80),
    ] {
        let p = &PRODUCTS[&pid];
        let control = *p.battery_control().unwrap();
        assert_eq!(p.interface, Some(interface));
        assert_eq!(control, Control::Battery(tx));
        assert!(control.read_only());
        let link = meter(pid, tx, None, None, vec![0, 1], vec![0, 127]);
        let mut session = Session::from_controls(link, vec![], None);
        assert_eq!(
            session.battery(pid, &Default::default()).unwrap(),
            (49, Charge::Known(true))
        );
        assert!(Control::Battery(tx ^ 0x80).read(&mut fake(pid)).is_err());
        for (status, charge) in charging.into_iter().enumerate() {
            let mut link = meter(pid, tx, None, None, vec![0, status as u8], vec![0, 127]);
            assert_eq!(control.read(&mut link).unwrap(), Value::Battery(49, charge));
        }
    }
    for pid in [0x904, 0xa21, 0x2ca, 0x2ce] {
        assert_eq!(
            PRODUCTS[&pid].battery_control().copied(),
            matches!(pid, 0x2ca | 0x2ce).then_some(Control::BluetoothBattery)
        );
        assert!(Control::Battery(0).read(&mut fake(pid)).is_err());
    }
    let via = Some((crate::model::DOCK, true));
    let control = Control::Battery(0x80);
    for (status, charge) in charging.into_iter().enumerate() {
        let mut valid = meter(0x2da, 0x80, via, None, vec![0, status as u8], vec![0, 255]);
        assert_eq!(
            control.read(&mut valid).unwrap(),
            Value::Battery(100, charge)
        );
    }
    for (pid, tx, route) in [
        (0x2cc, 0, via),
        (0x2c9, 0x80, Some((crate::pairing::DOCK_PRO, false))),
    ] {
        let mut invalid = meter(pid, tx, route, None, vec![0, 0], vec![0, 255]);
        assert!(Control::Battery(tx).read(&mut invalid).is_err());
    }
    // Link rejects mismatched selectors before decoding. The level
    // still needs its own complete, correctly addressed reply.
    for status in [vec![1, 0], vec![1, 2], vec![1, 3], vec![0, 7], vec![0]] {
        let mut partial = meter(0x2c9, 0x80, via, None, status, vec![0, 80]);
        assert_eq!(
            control.read(&mut partial).unwrap(),
            Value::Battery(31, Charge::Unavailable)
        );
    }
    for (status, level, moved) in [
        (vec![0, 1], vec![1, 80], None),
        (vec![0, 1], vec![0], None),
        (vec![0, 1], vec![0, 80], Some(1)),
        (vec![0, 1], vec![0, 80], Some(2)),
    ] {
        let mut invalid = meter(0x2c9, 0x80, via, moved, status, level);
        assert!(control.read(&mut invalid).is_err());
    }
}

#[test]
fn level_only_mice_never_request_charging_status() {
    struct LevelOnly {
        expected_tx: u8,
        device: Simulated,
    }
    impl crate::link::Transport for LevelOnly {
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            assert_eq!(b[1], self.expected_tx);
            assert_eq!(b[5..8], [2, 7, 0x80]);
            self.device.send(b)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.device.recv()
        }
    }
    for pid in [0x62, 0x83, 0x94, 0x9c, 0xb4, 0xb8, 0xb9, 0xd3, 0xd4, 0xe0] {
        let expected_tx = if pid == 0x83 { 0xff } else { 0x1f };
        let c = Control::Battery(expected_tx);
        assert!(PRODUCTS[&pid].controls.contains(&c));
        let mut link = Link {
            pid,
            io: Box::new(LevelOnly {
                expected_tx,
                device: Simulated::default(),
            }),
        };
        assert_eq!(
            c.read(&mut link).unwrap(),
            Value::Battery(100, Charge::LevelOnly)
        );
    }
}

#[test]
fn receiver_indicators_and_link_quality_belong_to_the_original_radio() -> Result<()> {
    use Control::{ReceiverLeds as Leds, ReceiverQuality as Quality};
    for (&pid, product) in &*PRODUCTS {
        let triple = matches!(pid, 0xbf | 0xe6 | 0xf0 | 0xb005);
        assert_eq!(product.controls.contains(&Leds), triple);
        assert_eq!(product.controls.contains(&Quality), triple);
        for &c in product
            .controls
            .iter()
            .filter(|c| c.original_receiver_only())
        {
            let sim = Simulated {
                receiver: Some((crate::model::DOCK, false)),
                ..Default::default()
            };
            let writes = sim.writes.clone();
            let mut l = Link {
                pid,
                io: Box::new(sim),
            };
            let _ = read_controls_with(product, &mut l, |field, _| {
                assert!(!field.original_receiver_only());
                bail!("skip unrelated control")
            });
            assert!(c.read(&mut l).is_err());
            assert!(
                c.change(
                    &mut l,
                    Value::ReceiverLeds([1, 2, 3]),
                    Value::ReceiverLeds([0, 2, 3])
                )
                .is_err()
            );
            assert!(writes.borrow().is_empty());
        }
        if !triple {
            continue;
        }
        let sim = Simulated::default();
        let writes = sim.writes.clone();
        let mut l = Link {
            pid,
            io: Box::new(sim),
        };
        let mut modes = [1, 2, 3];
        for i in 0..3 {
            let old = Value::ReceiverLeds(modes);
            assert_eq!(Leds.read(&mut l)?, old);
            modes[i] = [2, 0, 4][i];
            Leds.change(&mut l, old, Value::ReceiverLeds(modes))?;
            assert_eq!(
                writes.borrow()[i],
                [0x1f, 7, 0x15, modes[0], modes[1], modes[2]]
            );
        }
        assert!(
            Leds.change(
                &mut l,
                Value::ReceiverLeds([1, 2, 3]),
                Value::ReceiverLeds([0; 3])
            )
            .is_err()
        );
        assert_eq!(Quality.read(&mut l)?, Value::ReceiverQuality(4));
        assert!(Quality.read_only());
        assert!(
            Quality
                .change(&mut l, Value::ReceiverQuality(4), Value::ReceiverQuality(2))
                .is_err()
        );
        assert_eq!(writes.borrow().len(), 3);
    }
    for q in [0, 1, 2, 3, 4, 5, 255] {
        let mut sim = Simulated::default();
        sim.values.insert((7, 0x16, 0, 0), vec![q]);
        let mut session = Session(
            Some((
                Link {
                    pid: 0xe6,
                    io: Box::new(sim),
                },
                vec![],
            )),
            None,
            None,
            None,
        );
        assert_eq!(session.receiver_quality(0xf0), None);
        assert_eq!(
            session.receiver_quality(0xe6),
            (1..=4).contains(&q).then_some(q)
        );
    }
    Ok(())
}

#[test]
fn raptor_input_ids_identify_the_model_without_opening_a_usb_route() {
    for (model, first) in [(display::STANDARD, 0x1400), (display::FAST, 0x1405)] {
        for (offset, port) in [(0, "HDMI"), (1, "DisplayPort"), (2, "USB-C")] {
            let id = first + offset;
            let p = &PRODUCTS[&id];
            assert_eq!((p.model, p.variant), (model, "Monitor"));
            assert_eq!(p.connection_id(), format!("RZR{id:04X} · {port}"));
            assert_eq!(p.support(), "Identification only");
            assert!(p.interface.is_none() && !p.has_hardware());
            assert!(!display::supported(id));
            #[cfg(target_os = "linux")]
            assert!(units::access::commands(id).is_none());
        }
    }
    for id in [0x1403, 0x1404, 0x1408] {
        assert!(display::port(id).is_none() && !PRODUCTS.contains_key(&id));
    }
}

#[test]
fn classic_bluetooth_ids_have_no_inherited_usb_or_radio_commands() {
    for (pid, model) in [(0x14, 0x13), (0x56, 0x48), (0x49, 0x49), (0x206, 0x206)] {
        let p = &PRODUCTS[&pid];
        assert_eq!(p.model, model);
        assert!(p.bluetooth && p.connection_id() == format!("Bluetooth {pid:04X}"));
        assert!(p.interface.is_none() && p.controls.is_empty());
        assert!(!p.has_controls() && !p.can_assign() && !p.can_write());
        // The generic local Snap Tap panel is available on all keyboards.
        if p.family == "Keyboard" {
            assert_eq!(p.tabs(), ["Customize", "Overview"]);
            assert!(crate::game_keys::software_snap_tap(p));
        } else {
            assert_eq!(p.tabs(), ["Overview"]);
        }
        assert!(onboard::spec(pid).is_none() && !onboard::bluetooth(pid));
    }
    assert!(PRODUCTS[&0x48].can_write());
    assert!(PRODUCTS[&0x13].can_assign());
    assert!(!PRODUCTS[&0x4a].bluetooth);
}

#[test]
fn catalog_separates_editors_and_transport_aliases() {
    assert_eq!(
        PRODUCTS.values().filter(|p| p.variant == "Main").count(),
        336
    );
    for p in PRODUCTS.values() {
        assert!(PRODUCTS.contains_key(&p.model), "{:04X}", p.pid);
        if p.dedicated() || p.variant == "Shared" {
            assert!(p.controls.is_empty())
        }
        if p.variant == "BLE" {
            assert!(p.bluetooth && p.interface.is_none());
            if p.pid == ble::KITTY_V3
                || matches!(p.family, "Mouse" | "Keyboard")
                    && !matches!(p.pid, 0x0049 | 0x0056 | 0x0206)
            {
                assert_eq!(p.controls.first(), Some(&Control::BluetoothBattery));
                if p.family == "Keyboard" && p.pid != 0x0278 {
                    assert!(matches!(
                        p.controls.as_slice(),
                        [
                            Control::BluetoothBattery,
                            Control::BluetoothEffect { zone: 0, .. }
                        ]
                    ));
                } else if p.family == "Mouse" {
                    assert_eq!(
                        p.controls.last(),
                        Some(&Control::BluetoothStages { editable: true })
                    );
                    assert!(matches!(
                        p.controls[1..p.controls.len() - 1],
                        [Control::BluetoothMouseSleep]
                            | [Control::BluetoothMouseSleep, Control::BluetoothThreshold]
                    ));
                } else {
                    assert_eq!(p.controls.len(), 1);
                }
            } else if p.pid == ble::lighting::STRIPS {
                assert_eq!(p.controls.len(), 3);
                assert!(
                    p.controls
                        .iter()
                        .all(|c| matches!(c, Control::BluetoothEffect { zone: 26..=28, .. }))
                );
            } else {
                assert!(p.controls.is_empty());
            }
        }
    }
    assert_eq!(PRODUCTS[&0xa8].model, 0xa7);
    for p in PRODUCTS.values().filter(|p| !p.controls.is_empty()) {
        #[cfg(not(target_os = "macos"))]
        if p.pid == 0x30a {
            assert_eq!(
                p.controls,
                [
                    Control::BoardLeds,
                    Control::BoardColor(2),
                    Control::BoardColor(3)
                ]
            );
            continue;
        }
        if stream::known(p.pid) {
            assert_eq!(
                p.controls,
                [Control::StreamFirmware, Control::StreamBrightness]
            );
            continue;
        }
        if ble::known(p.pid) {
            ble::tests::check_route(p);
            continue;
        }
        if p.pid == 0x53e {
            mixer::tests::check_route(p);
            continue;
        }
        if nxp::known(p.pid) {
            assert_eq!(p.controls, nxp::controls(p.pid));
            assert!(p.interface.is_none());
            continue;
        }
        if microphone::supported(p.pid) {
            assert!(p.controls.iter().copied().eq(microphone::fields(p.pid)));
            continue;
        }
        if matches!(p.pid, 0xf45 | 0xf6d | 0xf51) {
            accessory::tests::check_route(p);
            continue;
        }
        if gamepad::layout(p.pid).is_some() {
            gamepad::tests::check_route(p);
            continue;
        }
        if camera::supported(p.pid) {
            assert_eq!(p.controls, camera::controls(p.pid));
            continue;
        }
        if matches!(p.controls.first(), Some(Control::Sound(_))) {
            assert_eq!(p.controls, sound::controls(p.pid, p.interface).unwrap());
            continue;
        }
        if let Some((interface, control)) = kraken::route(p.pid) {
            assert_eq!(p.interface, Some(interface));
            assert_eq!(p.controls, [control]);
            continue;
        }
        if p.pid == 0xf35 {
            // Hanbo uses its own interrupt transport and frame tests.
            assert_eq!(p.interface, Some(0));
            assert_eq!(p.controls, hanbo::controls());
            continue;
        }
        let rows = simulated_controls(p, &mut fake(p.pid));
        assert!(
            !rows.is_empty() && rows.iter().all(|(_, v)| v.is_ok()),
            "PID {:04X} {rows:?}",
            p.pid
        );
    }
    assert!(
        PRODUCTS[&0xa7]
            .controls
            .contains(&Control::Dpi { tx: 31, max: 30000 })
    );
    assert!(PRODUCTS[&0x257].controls.contains(&Control::Brightness {
        tx: 63,
        extended: true,
        zone: 5
    }));
    assert!(Session::default().read(0xffff).is_err());
    assert!(Session::default().read(0xe9).is_err());
}

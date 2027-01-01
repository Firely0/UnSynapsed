use super::*;

#[test]
fn blackwidow_short_mode_is_scoped_to_matching_routes() {
    for (pid, tx) in [(0x028d, 0x1f), (0x02b4, 0xff), (0x0258, 0), (0x0295, 0)] {
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        sim.values.insert((0, 4, 0, 0), vec![3]);
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        assert!(onboard::driver_mode(&mut link, tx).is_err());
        assert!(writes.borrow().is_empty());
    }
}

#[test]
fn chroma_list_rejections_keep_their_typed_status_and_skip_the_active_read() {
    struct Denied(Simulated);
    impl crate::link::Transport for Denied {
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            assert_eq!(b[6], 15);
            assert!(matches!(b[7], 0x80 | 0x81 | 0x84));
            self.0.send(b)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut b = self.0.recv()?;
            if b[7] == 0x81 {
                b[0] = 5;
            }
            Ok(b)
        }
    }
    let mut connections = 0;
    for p in PRODUCTS
        .values()
        .filter(|p| p.family == "Keyboard" && legacy_matrix::find(p.pid).is_none())
    {
        let Some(tx) = p.controls.iter().find_map(|c| match c {
            Control::Chroma(tx) => Some(*tx),
            _ => None,
        }) else {
            continue;
        };
        let [h, w] = keyboard_backlight(p.pid).map_or([6, 22], |(_, size)| size);
        let mut sim = Simulated::default();
        sim.values.insert((15, 0, 0, 0), vec![5, 1, 3, h, w]);
        let mut link = Link {
            pid: p.pid,
            io: Box::new(Denied(sim)),
        };
        let mut first = ReadFailure::default();
        // Restrict this probe to the Chroma endpoint.
        let keyboard = Product {
            pid: p.pid,
            model: p.model,
            variant: p.variant,
            family: p.family,
            name: p.name,
            bluetooth: p.bluetooth,
            interface: p.interface,
            controls: vec![Control::Chroma(tx)],
        };
        let rows = read_controls_observed(&keyboard, &mut link, &mut first, Control::read);
        let effect = Control::Effect {
            tx,
            zone: 5,
            mask: 0,
        };
        assert!(
            rows.contains(&(effect, Err("0F/81 unsupported".to_owned()))),
            "{:04X}",
            p.pid
        );
        assert_eq!(first.status(&rows).and_then(|s| s.code_for(p.pid)), Some(5));
        assert_eq!(p.diagnostic_label(effect), Some("Backlight effect"));
        connections += 1;
    }
    assert!(connections > 40);
}

#[test]
fn tkl_effect_discovery_retains_the_failed_stage_without_authorizing_a_color() -> Result<()> {
    // Simulated negative cases, not reports from this keyboard. Keep
    // the cable and its own receiver separate even on the same model.
    for (pid, tx) in [
        (0x02d7, 0x1f),
        (0x02d5, 0x9f),
        (0x02d4, 0x1f),
        (0x02d2, 0x9f),
    ] {
        let p = &PRODUCTS[&pid];
        assert!(p.controls.contains(&Control::Chroma(tx)));
        let level = Control::Zone { tx, zone: 5 };
        for (list, effect, phase) in [
            (vec![5], None, "0F/81"),
            (vec![5, 8], None, "0F/81"),
            (vec![4, 1], None, "0F/81"),
            (vec![5, 1], Some(vec![0, 5, 3, 0, 0, 0]), "0F/82"),
            (vec![5, 1], Some(vec![1, 5, 1, 0, 0, 1, 7, 1, 9]), "0F/82"),
            (vec![5, 1], Some(vec![0, 5, 1, 0, 0, 1]), "0F/82"),
            (
                vec![5, 1, 3],
                Some(vec![0, 5, 3, 0, 0, 1, 7, 1, 9]),
                "0F/82",
            ),
        ] {
            let mut sim = Simulated::default();
            let writes = sim.writes.clone();
            sim.values.insert((15, 0, 0, 0), vec![5, 1, 3, 6, 22]);
            sim.values.insert((15, 4, 0, 5), vec![0, 5, 102]);
            sim.values.insert((15, 1, 0, 0), list);
            if let Some(bytes) = effect {
                sim.values.insert((15, 2, 0, 5), bytes);
            }
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let (slot, rows, _) = verified_controls(p, &mut link)?;
            assert!(rows.contains(&(level, Ok(Value::Brightness(102)))));
            let (unread, error) = rows
                .iter()
                .find(|(c, _)| matches!(*c, Control::Effect { tx: t, zone: 5, .. } if t == tx))
                .unwrap();
            assert_eq!(unread.read_only(), phase == "0F/81");
            let reason = error.as_ref().unwrap_err();
            assert!(reason.contains(phase), "{pid:04X} {reason}");
            let allowed: Vec<_> = rows
                .iter()
                .filter_map(|(c, v)| v.as_ref().ok().map(|&v| (*c, v)))
                .collect();
            let next = Value::Effect(1, [9, 4, 3]);
            assert!(quick_lighting::Plan::build(pid, &allowed, None, Some(next)).is_err());
            assert!(quick_lighting::Plan::build(pid, &allowed, Some(50), None).is_ok());
            let mut session = Session::from_controls(link, allowed, slot);
            assert!(
                session
                    .apply(Change {
                        pid,
                        control: *unread,
                        previous: Value::Effect(3, [0; 3]),
                        next,
                    })
                    .is_err()
            );
            assert!(writes.borrow().is_empty());
        }
    }
    for pid in [0x02d6, 0x02d3] {
        assert!(PRODUCTS[&pid].bluetooth && !scenes::candidate(pid));
    }
    Ok(())
}

#[test]
fn tkl_static_reread_permits_only_the_verified_live_effect() -> Result<()> {
    for (pid, tx) in [
        (0x02d7, 0x1f),
        (0x02d5, 0x9f),
        (0x02d4, 0x1f),
        (0x02d2, 0x9f),
    ] {
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        sim.values.insert((15, 0, 0, 0), vec![5, 1, 3, 6, 22]);
        sim.values.insert((15, 4, 0, 5), vec![0, 5, 102]);
        sim.values
            .insert((15, 2, 0, 5), vec![0, 5, 1, 0, 0, 1, 16, 8, 2]);
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let (slot, rows, _) = verified_controls(&PRODUCTS[&pid], &mut link)?;
        let allowed: Vec<_> = rows
            .into_iter()
            .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
            .collect();
        let color = Value::Effect(1, [9, 4, 3]);
        let plan = quick_lighting::Plan::build(pid, &allowed, None, Some(color))?;
        assert!(writes.borrow().is_empty());
        let mut session = Session::from_controls(link, allowed, slot);
        session.apply_quick_lighting(plan)?;
        assert_eq!(
            *writes.borrow(),
            [vec![tx, 15, 2, 0, 5, 1, 0, 0, 1, 9, 4, 3]]
        );
    }
    Ok(())
}

#[test]
fn keyboard_spectrum_ignores_only_the_unused_live_backlight_palette() -> Result<()> {
    let effect = |tx, mask| Control::Effect { tx, zone: 5, mask };
    let spectrum = effect(0x1f, 1 << 3);
    let report = vec![0, 5, 3, 0, 0, 1, 17, 22, 254];
    let device = |pid, slot, bytes| {
        let mut sim = Simulated::default();
        sim.values.insert((15, 2, slot, 5), bytes);
        Link {
            pid,
            io: Box::new(sim),
        }
    };
    let mut link = device(0x028d, 0, report.clone());
    assert_eq!(spectrum.read(&mut link)?, Value::Effect(3, [0; 3]));
    assert!(effect(0x1f, 1 << 1).read(&mut link).is_err());
    assert!(effect(0x3f, 1 << 3).read(&mut link).is_err());
    // A shared keyboard protocol alone is not evidence that another
    // device can restore this effect with the unused palette removed.
    for p in PRODUCTS.values().filter(|p| {
        p.pid != 0x028d && p.family == "Keyboard" && p.controls.contains(&Control::Chroma(0x1f))
    }) {
        assert!(
            spectrum
                .read(&mut device(p.pid, 0, report.clone()))
                .is_err()
        );
    }
    for bytes in [
        vec![0, 5, 3, 0, 0, 1, 0, 0],
        vec![0, 5, 3, 0, 0, 2, 0, 0, 1],
        vec![0, 5, 3, 1, 0, 1, 0, 0, 1],
        vec![0, 5, 3, 0, 4, 1, 255, 0, 0],
        vec![0, 4, 3, 0, 0, 1, 0, 0, 1],
        vec![1, 5, 3, 0, 0, 1, 0, 0, 1],
    ] {
        assert!(spectrum.read(&mut device(0x028d, 0, bytes)).is_err());
    }
    let mut stored = report.clone();
    stored[0] = 1;
    assert!(spectrum.read_at(&mut device(0x028d, 1, stored), 1).is_err());
    assert!(spectrum.read(&mut device(0x0f52, 0, report)).is_err());
    Ok(())
}

#[test]
fn blackwidow_can_change_startup_spectrum_to_static_without_touching_brightness() -> Result<()> {
    let pid = 0x028d;
    let mut sim = Simulated::default();
    let writes = sim.writes.clone();
    sim.values.insert((15, 0, 0, 0), vec![5, 1, 1, 1, 18]);
    sim.values
        .insert((15, 2, 0, 5), vec![0, 5, 3, 0, 0, 1, 255, 0, 0]);
    sim.values.insert((15, 4, 0, 5), vec![0, 5, 102]);
    let mut link = Link {
        pid,
        io: Box::new(sim),
    };
    let allowed: Vec<_> = read_controls(&PRODUCTS[&pid], &mut link)
        .into_iter()
        .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
        .collect();
    assert!(allowed.iter().any(|(_, v)| *v == Value::Effect(3, [0; 3])));
    assert!(writes.borrow().is_empty());
    let plan =
        quick_lighting::Plan::build(pid, &allowed, None, Some(Value::Effect(1, [0, 192, 192])))?;
    let mut session = Session::from_controls(link, allowed, Some(1));
    session.apply_quick_lighting(plan)?;
    assert_eq!(
        *writes.borrow(),
        [vec![0x1f, 15, 2, 0, 5, 1, 0, 0, 1, 0, 192, 192]]
    );
    Ok(())
}

#[test]
fn thunderbolt_5_startup_spectrum_is_scoped_to_the_dock() {
    let mut sim = Simulated::default();
    sim.values
        .insert((15, 2, 0, 5), vec![0, 5, 3, 0, 4, 1, 255, 0, 0]);
    let mut link = Link {
        pid: 0xf52,
        io: Box::new(sim),
    };
    let effect = |tx, mask| Control::Effect { tx, zone: 5, mask };
    let spectrum = effect(0x1f, 1 << 3);
    assert_eq!(spectrum.read(&mut link).unwrap(), Value::Effect(3, [0; 3]));
    assert!(effect(0x1f, 1 << 1).read(&mut link).is_err());
    assert!(effect(0x3f, 1 << 3).read(&mut link).is_err());
    link.pid = display::FAST;
    assert!(spectrum.read(&mut link).is_err());
}

#[test]
fn thunderbolt_5_can_change_the_startup_effect_to_static() -> Result<()> {
    let mut sim = Simulated::default();
    let writes = sim.writes.clone();
    sim.values.insert((15, 0, 0, 0), vec![5, 1, 1, 1, 18]);
    sim.values
        .insert((15, 2, 0, 5), vec![0, 5, 3, 0, 4, 1, 255, 0, 0]);
    let mut link = Link {
        pid: 0xf52,
        io: Box::new(sim),
    };
    let allowed: Vec<_> = read_controls(&PRODUCTS[&0xf52], &mut link)
        .into_iter()
        .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
        .collect();
    let plan =
        quick_lighting::Plan::build(0xf52, &allowed, None, Some(Value::Effect(1, [1, 2, 3])))?;
    let mut session = Session::from_controls(link, allowed, None);
    session.apply_quick_lighting(plan)?;
    assert_eq!(
        *writes.borrow(),
        [vec![0x1f, 15, 2, 0, 5, 1, 0, 0, 1, 1, 2, 3]]
    );
    Ok(())
}

#[test]
fn physical_raptor_short_spectrum_is_scoped_to_backlight() {
    let mut sim = Simulated::default();
    sim.values.insert((15, 2, 0, 5), vec![0, 5, 3]);
    let mut link = Link {
        pid: display::FAST,
        io: Box::new(sim),
    };
    let effect = Control::Effect {
        tx: 31,
        zone: 5,
        mask: 8,
    };
    assert_eq!(effect.read(&mut link).unwrap(), Value::Effect(3, [0; 3]));
    link.pid = 0xa4;
    assert!(effect.read(&mut link).is_err());
}

#[test]
fn blade_16_region_list_with_trailing_zero() {
    // Captured read-only from a Blade 16 (029F): 0F:80 declares 11 bytes,
    // the keyboard (zone 5, 6 x 16) and the lid logo (zone 4), then 00.
    let real = [
        0x05, 0x19, 0x03, 0x06, 0x10, 0x04, 0x19, 0x05, 0x01, 0x01, 0x00,
    ];
    assert_eq!(region_records(&real).unwrap(), &real[..10]);
    for padding in 1..=4 {
        let mut padded = real[..10].to_vec();
        padded.resize(10 + padding, 0);
        assert_eq!(region_records(&padded).unwrap(), &real[..10]);
        padded[9 + padding] = 1;
        assert!(region_records(&padded).is_err());
    }
    let mut sim = Simulated::default();
    sim.values.insert((15, 0, 0, 0), real.to_vec());
    let mut link = Link {
        pid: 0x29f,
        io: Box::new(sim),
    };
    assert_eq!(
        regions(&mut link, 0x1f).unwrap(),
        [5, 4].map(|zone| Control::Zone { tx: 0x1f, zone })
    );
    // Anything other than short zero padding is still rejected.
    assert!(region_records(&real[..9]).is_err());
    assert!(region_records(&[0x05, 0x19, 0x03, 0x06, 0x10, 0x04]).is_err());
    assert!(region_records(&[0; 4]).is_err());
    assert!(region_records(&[]).is_err());
}

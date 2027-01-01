use super::*;

#[test]
fn system_battery_follow_projects_only_the_reviewed_control_and_restores_volatile_idle()
-> Result<()> {
    use crate::activity::Activity;
    use system::{banks::*, follow::*};
    let pid = 0x2c7;
    let c = Control::BladeBrightness;
    let io = Simulated::default();
    let recorded = io.writes.clone();
    let mut editor = Session::default();
    let mut l = Link {
        pid,
        io: Box::new(io),
    };
    let old = c.read(&mut l)?;
    editor.0 = Some((l, vec![(c, old)]));
    let mut b = Banks {
        linked: false,
        ..Default::default()
    };
    b.plugged.lights.keyboard = Some(Brightness {
        level: 100,
        enabled: true,
    });
    b.battery.lights.keyboard = Some(Brightness {
        level: 10,
        enabled: true,
    });
    b.battery.lights.lid = Some(system::Logo::Breathing);
    b.shared.off.low = Some(20);
    let power = |source| Supply {
        source: Some(source),
        percent: Some(50),
    };
    let battery = power(Source::Battery);
    let ac = power(Source::Plugged);
    let a = Activity::default();
    let mut r = Request {
        pid,
        profile: "Travel".into(),
        banks: b,
        action: Action::Edit(c, Source::Battery),
        expected: vec![(c, old)],
    };
    let mut rule = Rule::change(None, &mut editor, r.clone(), ac, a)?.unwrap();
    assert!(
        recorded.borrow().is_empty(),
        "editing the inactive bank only arms it"
    );
    assert_eq!(
        rule.tick(&mut editor, battery, a)?,
        [(c, Value::Brightness(26))]
    );
    assert!(rule.tick(&mut editor, battery, a)?.is_empty());
    assert_eq!(
        rule.tick(&mut editor, ac, a)?,
        [(c, Value::Brightness(255))]
    );
    assert_eq!(
        recorded.borrow().as_slice(),
        [vec![31, 3, 3, 1, 5, 26], vec![31, 3, 3, 1, 5, 255]]
    );
    r.action = Action::Off;
    let mut rule = Rule::change(Some(rule), &mut editor, r, ac, a)?.unwrap();
    let low = Supply {
        percent: Some(15),
        ..battery
    };
    rule.tick(&mut editor, low, a)?;
    rule.tick(&mut editor, low, a)?;
    rule.restore(&mut editor)?;
    assert_eq!(
        recorded.borrow()[2..],
        [
            vec![31, 3, 3, 1, 5, 26],
            vec![31, 3, 3, 0, 5, 0],
            vec![31, 3, 3, 0, 5, 127]
        ]
    );
    // Simulate an out-of-band edit between source changes.
    system::set_level(&mut editor.0.as_mut().unwrap().0, 1, 22)?;
    assert!(rule.tick(&mut editor, ac, a).is_err());
    assert_eq!(recorded.borrow().len(), 6);
    Ok(())
}

#[test]
fn incomplete_charge_read_preserves_the_limit_but_never_enables_writes() -> Result<()> {
    let c = Control::System(system::Field::Charge);
    let mut partial = 0;
    for p in PRODUCTS.values().filter(|p| p.controls.contains(&c)) {
        let mut transport = Simulated::default();
        let writes = transport.writes.clone();
        transport.values.insert((7, 18, 0, 0), vec![0xc1]);
        transport.values.insert((7, 15, 0, 0), vec![]);
        let mut l = Link {
            pid: p.pid,
            io: Box::new(transport),
        };
        let old = c.read(&mut l)?;
        let Value::Optimizer(mut charge) = old else {
            unreachable!()
        };
        assert_eq!(charge.display(), "65%");
        assert_eq!(charge.full, None);
        let unavailable = charge.missing_override(p.pid);
        charge.limit = 70;
        let edit = c.change(&mut l, old, Value::Optimizer(charge));
        if unavailable {
            partial += 1;
            assert!(edit.is_err());
            charge.full = Some(false);
            assert!(c.change(&mut l, old, Value::Optimizer(charge)).is_err());
            assert!(writes.borrow().is_empty());
        } else {
            edit?;
            assert_eq!(*writes.borrow(), [vec![31, 7, 18, 0xc6]]);
        }
    }
    assert_eq!(partial, 8);
    for invalid in [vec![], vec![0x80], vec![0xff], vec![52], vec![80, 0]] {
        let mut sim = Simulated::default();
        sim.values.insert((7, 18, 0, 0), invalid);
        let mut l = Link {
            pid: 0x02b7,
            io: Box::new(sim),
        };
        assert!(c.read(&mut l).is_err());
    }
    Ok(())
}

#[test]
fn charge_advisory_needs_an_exact_controller_and_a_recognized_sku_byte() -> Result<()> {
    let c = Control::System(system::Field::Charge);
    let mut warnings = 0;
    for p in PRODUCTS.values().filter(|p| p.controls.contains(&c)) {
        for sku in (0..=u8::MAX)
            .map(|byte| vec![byte])
            .chain([vec![], vec![4, 0]])
        {
            let expected = matches!(p.pid, 671 | 672 | 694..=696 | 709..=711 | 736 | 737)
                && matches!(sku.as_slice(), [4..=7]);
            let mut sim = Simulated::default();
            let writes = sim.writes.clone();
            sim.values.insert((13, 15, 0, 0), sku);
            sim.values.insert((7, 18, 0, 0), vec![0xc1]);
            sim.values.insert((7, 15, 0, 0), vec![4]);
            let mut l = Link {
                pid: p.pid,
                io: Box::new(sim),
            };
            let old = c.read(&mut l)?;
            let Value::Optimizer(mut rule) = old else {
                unreachable!()
            };
            assert_eq!(rule.battery_warning, expected);
            assert_eq!(rule.limit, 65);
            assert_eq!(rule.full, system::one_full_charge(p.pid).then_some(true));
            assert!(!serde_json::to_string(&rule)?.contains("warning"));
            warnings += usize::from(rule.battery_warning);
            rule.battery_warning = !expected;
            assert!(c.change(&mut l, old, Value::Optimizer(rule)).is_err());
            assert!(writes.borrow().is_empty());
            if expected {
                rule.battery_warning = true;
                rule.limit = 70;
                c.change(&mut l, old, Value::Optimizer(rule))?;
                assert_eq!(*writes.borrow(), [vec![31, 7, 18, 0xc6]]);
            }
        }
    }
    assert_eq!(warnings, 40);
    Ok(())
}

#[test]
fn system_charge_is_global_and_never_replaces_other_power_bits() -> Result<()> {
    use system::Field;
    let c = Control::System(Field::Charge);
    let mut count = 0;
    let mut overrides = 0;
    for p in PRODUCTS.values().filter(|p| p.controls.contains(&c)) {
        count += 1;
        assert!(c.live_only());
        assert_eq!(saved::starting_value(p.pid, c), None);
        let mut transport = Simulated::default();
        let written = transport.writes.clone();
        transport.values.insert((7, 15, 0, 0), vec![0b1011_1011]);
        let mut l = Link {
            pid: p.pid,
            io: Box::new(transport),
        };
        let old = c.read(&mut l)?;
        let Value::Optimizer(mut charge) = old else {
            unreachable!()
        };
        assert!(!charge.enabled);
        charge.enabled = true;
        charge.limit = 52;
        assert!(
            c.change(&mut l, old, Value::Optimizer(charge)).is_err() && written.borrow().is_empty()
        );
        charge.limit = 65;
        let active = Value::Optimizer(charge);
        assert!(!saved::accepts(p.pid, c.label(), active));
        c.change(&mut l, old, active)?;
        assert_eq!(*written.borrow(), [vec![31, 7, 18, 0xc1]]);
        if charge.full == Some(false) {
            overrides += 1;
            charge.full = Some(true);
            let once = Value::Optimizer(charge);
            c.change(&mut l, active, once)?;
            assert_eq!(written.borrow().last(), Some(&vec![31, 7, 15, 0xbf]));
            charge.full = Some(false);
            charge.enabled = false;
            c.change(&mut l, once, Value::Optimizer(charge))?;
            assert_eq!(
                &written.borrow()[2..],
                [vec![31, 7, 18, 65], vec![31, 7, 15, 0xbb]]
            );
        }
    }
    assert_eq!((count, overrides), (16, 8));
    Ok(())
}

#[test]
fn blade_keyboard_effect_checks_its_own_live_mask_and_never_writes_the_lid() -> Result<()> {
    let pid = system::static_frame::PID;
    let tx = 0x1f;
    let previous = Value::Effect(3, [0; 3]);
    let allowed = [
        (Control::Zone { tx, zone: 4 }, Value::Brightness(127)),
        (Control::Zone { tx, zone: 5 }, Value::Brightness(127)),
        (
            Control::Effect {
                tx,
                zone: 5,
                mask: 0x10d,
            },
            previous,
        ),
    ];
    let control = quick_lighting::Zone::separate_keyboard_effect(pid, &allowed).unwrap();
    for case in ["ok", "stale", "mask", "region", "no echo"] {
        let mut sim = Simulated::default();
        let mut regions = vec![4, 25, 5, 1, 1];
        if case != "region" {
            regions.extend([5, 25, 3, 6, 16]);
        }
        sim.values.insert((15, 0, 0, 0), regions);
        let ids = if case == "mask" {
            vec![5, 0, 3, 8]
        } else {
            vec![5, 0, 2, 3, 8]
        };
        sim.values.insert((15, 1, 0, 0), ids);
        sim.values.insert((15, 2, 0, 4), vec![0, 4]);
        let mode = if case == "stale" { 0 } else { 3 };
        sim.values.insert((15, 2, 0, 5), vec![0, 5, mode, 0, 0, 0]);
        sim.ignore_write = case == "no echo";
        let writes = sim.writes.clone();
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let lid = Control::Effect {
            tx,
            zone: 4,
            mask: 0x10d,
        };
        assert!(lid.read(&mut link).is_err());
        let mut session = Session::from_controls(link, allowed.to_vec(), None);
        let result = session.apply(Change {
            pid,
            control,
            previous,
            next: Value::Effect(2, [3, 9, 4]),
        });
        assert_eq!(result.is_ok(), case == "ok", "{case}: {result:?}");
        if matches!(case, "ok" | "no echo") {
            assert_eq!(
                *writes.borrow(),
                [vec![tx, 15, 2, 0, 5, 2, 1, 0, 1, 3, 9, 4]]
            );
        } else {
            assert!(writes.borrow().is_empty(), "{case}");
        }
    }
    Ok(())
}

#[test]
fn an_off_lid_can_be_read_without_a_style_but_cannot_be_changed_blindly() -> Result<()> {
    use system::{Field, Logo};
    let control = Control::System(Field::Lid);
    for product in PRODUCTS.values().filter(|p| p.controls.contains(&control)) {
        let profile = u8::from(matches!(product.pid, 0x2e0 | 0x2e1));
        for bad in [
            vec![profile, 4],
            vec![profile ^ 1, 4, 0],
            vec![profile, 5, 0],
            vec![profile, 4, 3],
        ] {
            for state in [0, 1] {
                let mut sim = Simulated::default();
                sim.values
                    .insert((3, 0, profile, 4), vec![profile, 4, state]);
                sim.values.insert((3, 2, profile, 4), bad.clone());
                let writes = sim.writes.clone();
                let mut link = Link {
                    pid: product.pid,
                    io: Box::new(sim),
                };
                if state == 0 {
                    let old = control.read(&mut link)?;
                    assert_eq!(old, Value::Logo(Logo::Off));
                    assert!(
                        control
                            .change(&mut link, old, Value::Logo(Logo::Breathing))
                            .is_err()
                    );
                } else {
                    assert!(control.read(&mut link).is_err());
                }
                assert!(writes.borrow().is_empty());
            }
            let mut sim = Simulated::default();
            sim.values.insert((3, 0, profile, 4), bad);
            let mut link = Link {
                pid: product.pid,
                io: Box::new(sim),
            };
            assert!(control.read(&mut link).is_err());
        }
    }
    Ok(())
}

#[test]
fn grouped_blade_lighting_checks_an_off_lid_before_writing_the_keyboard() {
    use system::{Field, Logo, banks::*, follow::*};
    let pid = system::static_frame::PID;
    let keyboard = Control::BladeBrightness;
    let lid = Control::System(Field::Lid);
    for (style, target) in [
        (vec![0, 4], Logo::Breathing),
        (vec![0, 4], Logo::Off),
        (vec![0, 4, 0], Logo::Breathing),
    ] {
        let mut io = Simulated::default();
        let writes = io.writes.clone();
        let blocked = target != Logo::Off && style.len() < 3;
        io.values.insert((3, 2, 0, 4), style);
        let link = Link {
            pid,
            io: Box::new(io),
        };
        let expected = vec![
            (keyboard, Value::Brightness(127)),
            (lid, Value::Logo(Logo::Off)),
        ];
        let mut session = Session::from_controls(link, expected.clone(), None);
        let mut banks = Banks::default();
        banks.shared.lights.keyboard = Some(Brightness {
            enabled: true,
            level: 100,
        });
        banks.shared.lights.lid = Some(target);
        let request = Request {
            pid,
            profile: "Lighting".into(),
            banks,
            action: Action::Follow,
            expected,
        };
        let result = Rule::change(
            None,
            &mut session,
            request,
            Supply::default(),
            Default::default(),
        );
        assert_eq!(result.is_err(), blocked);
        let mut packets = Vec::new();
        if !blocked {
            packets.push(vec![31, 3, 3, 1, 5, 255]);
            if target != Logo::Off {
                packets.extend([vec![31, 3, 2, 0, 4, 2], vec![31, 3, 0, 0, 4, 1]]);
            }
        }
        assert_eq!(*writes.borrow(), packets);
    }
}

#[test]
fn system_lighting_validates_location_and_preserves_old_profiles() -> Result<()> {
    use system::{Field, Logo};
    let c = Control::System(Field::Lid);
    let owners = PRODUCTS
        .values()
        .filter(|p| p.controls.contains(&c))
        .collect::<Vec<_>>();
    assert_eq!(owners.len(), 28);
    for p in owners {
        assert!(saved::accepts(p.pid, "Lid logo", Value::Toggle(false)));
        assert!(saved::accepts(
            p.pid,
            c.label(),
            Value::Logo(Logo::Breathing)
        ));
        assert!(
            p.family == "Laptop"
                && !p
                    .controls
                    .iter()
                    .any(|c| matches!(c, Control::BladeLogo { .. }))
        );
        let sim = Simulated::default();
        let writes = sim.writes.clone();
        let mut l = Link {
            pid: p.pid,
            io: Box::new(sim),
        };
        let p = u8::from(matches!(p.pid, 0x2e0 | 0x2e1));
        c.change(&mut l, Value::Logo(Logo::Off), Value::Logo(Logo::Breathing))?;
        assert_eq!(
            *writes.borrow(),
            [vec![31, 3, 2, p, 4, 2], vec![31, 3, 0, p, 4, 1]]
        );
        assert!(
            c.change(&mut l, Value::Logo(Logo::Off), Value::Logo(Logo::Static))
                .is_err()
        );
        assert_eq!(writes.borrow().len(), 2);
    }
    let mut l = fake(0x2c7);
    for (c, next) in [
        (Control::System(Field::Vapor), Value::Toggle(true)),
        (
            Control::System(Field::Sleep),
            Value::VaporSleep {
                mode: 2,
                minutes: 30,
            },
        ),
    ] {
        let old = c.read(&mut l)?;
        c.change(&mut l, old, next)?;
        assert_eq!(c.read(&mut l)?, next);
    }
    Ok(())
}

#[test]
fn pwm_reports_are_port_specific_and_read_only() {
    let pid = 0xf3c;
    let sim = fans();
    let writes = sim.writes.clone();
    let mut l = Link {
        pid,
        io: Box::new(sim),
    };
    let controls = read_controls(&PRODUCTS[&pid], &mut l);
    assert_eq!(controls.len(), 16);
    for (offset, (c, value)) in controls.into_iter().take(8).enumerate() {
        let old = value.unwrap();
        assert_eq!(old, Value::FanSpeed(1029 + offset as u16));
        assert!(c.change(&mut l, old, Value::FanSpeed(999)).is_err());
    }
    assert!(fan_speed(&mut l, 9, &[1; 8]).is_err());
    assert!(fan_speed(&mut l, 2, &[1, 0, 2]).is_err());
    assert!(fan_speed(&mut l, 3, &[1, 0, 2]).is_err());
    assert!(writes.borrow().is_empty());
}

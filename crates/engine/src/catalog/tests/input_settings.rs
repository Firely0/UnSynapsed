use super::*;

#[test]
fn lancehead_te_only_repairs_stages_on_the_matching_direct_route() -> Result<()> {
    let mut bytes = vec![4, 1, 1, 1, 3, 32, 3, 32, 3, 32];
    bytes.resize(38, 0);
    for (pid, tx, slot, receiver, valid) in [
        (0x0060, 0xff, 4, None, true),
        (0x0062, 0xff, 4, None, false),
        (0x0060, 0x3f, 4, None, false),
        (0x0060, 0xff, 3, None, false),
        (0x0060, 0xff, 4, Some((crate::model::DOCK, false)), false),
    ] {
        let mut sim = Simulated {
            receiver,
            ..Default::default()
        };
        sim.values.insert((4, 6, 0, 0), bytes.clone());
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let data = stages::fetch_slot(&mut link, tx, slot);
        if slot != 4 {
            assert!(data.is_err(), "a different profile replied");
            continue;
        }
        let data = data?;
        if !valid {
            assert_eq!(data, bytes);
        }
        assert_eq!(stages::decode_slot(&data, 16_000, slot).is_ok(), valid);
    }
    Ok(())
}

// Synthetic 04/86 reply for slot 4. The two rows repeat 800 and 1600 DPI.
const MIRRORED_STAGES: [u8; 17] = [4, 2, 2, 1, 3, 32, 3, 32, 3, 32, 2, 6, 64, 6, 64, 6, 64];

#[test]
fn stage_diagnostic_distinguishes_bad_ids_from_unknown_axis_data() {
    let mut table = MIRRORED_STAGES;
    for len in 0..table.len() {
        assert_eq!(stages::diagnostic(&table[..len]), None);
    }
    for (id, z, expected) in [
        (2, 1600, "IDs consecutive, Z mirrors X/Y"),
        (1, 1600, "IDs irregular, Z mirrors X/Y"),
        (2, 1601, "IDs consecutive, Z unexpected"),
        (1, 1601, "IDs irregular, Z unexpected"),
    ] {
        table[10] = id;
        table[15..17].copy_from_slice(&u16::to_be_bytes(z));
        assert_eq!(stages::diagnostic(&table).as_deref(), Some(expected));
    }
    table[8..10].fill(0);
    table[15..17].fill(0);
    assert_eq!(
        stages::diagnostic(&table).as_deref(),
        Some("IDs irregular, Z zero")
    );
}

#[test]
fn basilisk_v4_pro_saves_mirrored_dpi_stages_only_after_a_current_review() -> Result<()> {
    let target = Value::Stages {
        active: 1,
        count: 2,
        dpi: [[800; 2], [2400, 1600], [0; 2], [0; 2], [0; 2]],
    };
    let settings = BTreeMap::from([("DPI stages".into(), target)]);
    let device = |active, ignore_write| {
        let mut sim = Simulated {
            ignore_write,
            ..Default::default()
        };
        let mut data = MIRRORED_STAGES.to_vec();
        data[1] = active;
        sim.values.insert((4, 6, 0, 0), data);
        let writes = sim.writes.clone();
        let link = Link {
            pid: 0xe3,
            io: Box::new(sim),
        };
        (link, writes)
    };
    let (mut link, writes) = device(2, false);
    let plan = onboard_settings::review(&mut link, 4, &settings)?;
    assert_eq!(plan.len(), 1);
    assert!(writes.borrow().is_empty());
    // A changed selection invalidates the review. An ignored SET must
    // fail readback without resending it.
    for (active, ignored, attempts) in [(1, false, 0), (2, true, 1)] {
        let (mut other, sent) = device(active, ignored);
        assert!(onboard_settings::store(&mut other, &plan, |_| Ok(())).is_err());
        assert_eq!(sent.borrow().len(), attempts);
    }
    onboard_settings::store(&mut link, &plan, |_| Ok(()))?;
    assert_eq!(
        *writes.borrow(),
        [vec![
            0x1f, 4, 6, 4, 1, 2, 0, 3, 32, 3, 32, 0, 0, 1, 9, 96, 6, 64, 0, 0
        ]]
    );
    Ok(())
}

#[test]
fn basilisk_v4_pro_checks_the_stage_table_and_connection_before_saving() {
    let target = Value::Stages {
        active: 1,
        count: 1,
        dpi: [[800; 2], [0; 2], [0; 2], [0; 2], [0; 2]],
    };
    let settings = BTreeMap::from([("DPI stages".into(), target)]);
    let review = |pid, receiver, data| {
        let mut sim = Simulated {
            receiver,
            ..Default::default()
        };
        sim.values.insert((4, 6, 0, 0), data);
        let writes = sim.writes.clone();
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let result = onboard_settings::review(&mut link, 4, &settings);
        assert!(writes.borrow().is_empty());
        result
    };
    let mut data = MIRRORED_STAGES.to_vec();
    assert!(review(0xe3, None, data[..16].to_vec()).is_err());
    data.resize(38, 0);
    assert!(review(0xe2, None, data.clone()).is_ok());
    assert!(review(0xea, None, data.clone()).is_err());
    assert!(review(0xe3, Some((crate::model::DOCK, false)), data.clone()).is_err());
    data.resize(80, 0);
    assert!(review(0xe3, None, data.clone()).is_ok());
    // Wrong slot, repeated ID, unequal axes, unknown Z and nonzero extension.
    for (offset, value) in [(0, 3), (10, 1), (7, 33), (16, 63), (38, 1)] {
        let mut invalid = data.clone();
        invalid[offset] = value;
        assert!(review(0xe3, None, invalid).is_err(), "offset {offset}");
    }
}

#[test]
fn mechanical_switch_timings_use_their_own_reports_without_optical_storage() -> Result<()> {
    let c = Control::SwitchOptimization;
    for (pid, tx) in [
        (0x2cc, 0x1f),
        (0x2c9, 0x9f),
        (0x2d2, 0x9f),
        (0x2d4, 0x1f),
        (0x2d5, 0x9f),
        (0x2d7, 0x1f),
        (0x2e3, 0x1f),
    ] {
        assert!(PRODUCTS[&pid].controls.contains(&c));
        let sim = Simulated::default();
        let log = sim.writes.clone();
        let mut l = Link {
            pid,
            io: Box::new(sim),
        };
        let gaming = Value::SwitchOptimization(true);
        let typing = Value::SwitchOptimization(false);
        assert_eq!(c.read(&mut l)?, gaming);
        c.change(&mut l, gaming, typing)?;
        c.change(&mut l, typing, gaming)?;
        assert_eq!(
            *log.borrow(),
            [vec![tx, 2, 2, 1, 20, 25, 40], vec![tx, 2, 2, 0, 20, 0, 40]]
        );
        let mut sim = Simulated::default();
        sim.values.insert((2, 2, 0, 0), vec![0; 4]);
        let log = sim.writes.clone();
        l.io = Box::new(sim);
        assert!(c.change(&mut l, gaming, typing).is_err());
        assert!(log.borrow().is_empty());
    }
    Ok(())
}

#[test]
fn typing_timings_are_stored_only_after_live_verification() {
    for ignore_write in [true, false] {
        let mut sim = Simulated {
            ignore_write,
            ..Default::default()
        };
        sim.values.insert((2, 2, 0, 0), vec![0; 4]);
        let writes = sim.writes.clone();
        let mut l = Link {
            pid: 0x26c,
            io: Box::new(sim),
        };
        let c = Control::SwitchOptimization;
        let result = c.change(
            &mut l,
            Value::SwitchOptimization(true),
            Value::SwitchOptimization(false),
        );
        assert_eq!(result.is_err(), ignore_write);
        let mut commands = vec![vec![0x1f, 2, 2, 0, 20, 0, 40]];
        if !ignore_write {
            commands.push(vec![0x1f, 2, 0x15, 1, 0, 20, 0, 40]);
        }
        assert_eq!(*writes.borrow(), commands);
    }
}

#[test]
fn three_mode_cycle_keeps_a_valid_wheel_through_partial_writes() -> Result<()> {
    use scroll::{Cycle, Field};
    let control = Control::Scroll(Field::Mode);
    let old = Value::WheelModes(Cycle {
        active: 0,
        enabled: 1,
    });
    let next = Value::WheelModes(Cycle {
        active: 2,
        enabled: 4,
    });
    for ignore in [false, true] {
        let mut sim = Simulated {
            ignore_write: ignore,
            ..Simulated::default()
        };
        sim.values.insert((21, 11, 1, 0), vec![1, 1]);
        let writes = sim.writes.clone();
        let mut l = Link {
            pid: 0xe3,
            io: Box::new(sim),
        };
        assert_eq!(control.read(&mut l)?, old);
        assert!(control.change(&mut l, next, old).is_err());
        assert!(writes.borrow().is_empty());
        assert_eq!(control.change(&mut l, old, next).is_err(), ignore);
        let expected = [
            vec![31, 21, 11, 1, 5],
            vec![31, 2, 48, 1, 2],
            vec![31, 21, 11, 1, 4],
        ];
        assert_eq!(
            writes.borrow().as_slice(),
            &expected[..if ignore { 1 } else { 3 }]
        );
        assert_eq!(control.read(&mut l)?, if ignore { old } else { next });
    }
    Ok(())
}

#[test]
fn scroll_settings_use_verified_slot_and_own_generations_commands() -> Result<()> {
    use scroll::Field;
    let mut routes = 0;
    for p in PRODUCTS
        .values()
        .filter(|p| p.controls.contains(&Control::SmartReel))
    {
        routes += 1;
        let sim = Simulated::default();
        let writes = sim.writes.clone();
        let mut l = Link {
            pid: p.pid,
            io: Box::new(sim),
        };
        assert_eq!(p.controls.contains(&Control::FreeSpin), p.model != 226);
        assert!(!p.tabs().contains(&"Scrolling"));
        for (f, op) in [(Field::Reel, 35), (Field::Acceleration, 34)] {
            let c = Control::Scroll(f);
            assert_eq!(c.tab_for(p.pid), "Customize");
            if matches!(p.model, 170 | 153) {
                assert!(c.read(&mut l).is_err());
                continue;
            }
            assert_eq!(c.read(&mut l)?, Value::WheelLevel(2));
            c.change(&mut l, Value::WheelLevel(2), Value::WheelLevel(3))?;
            assert_eq!(writes.borrow_mut().pop().unwrap(), [31, 2, op, 1, 3]);
            assert!(
                c.change(&mut l, Value::WheelLevel(3), Value::WheelLevel(5))
                    .is_err()
            );
            if onboard::spec(p.pid).unwrap().feature("scrollWheel") {
                let settings = BTreeMap::from([(c.label().to_string(), Value::WheelLevel(1))]);
                let plan = onboard_settings::review(&mut l, 2, &settings)?;
                assert_eq!(plan.len(), 1);
                onboard_settings::store(&mut l, &plan, |_| Ok(()))?;
                assert_eq!(writes.borrow_mut().pop().unwrap(), [31, 2, op, 2, 1]);
                assert_eq!(c.read(&mut l)?, Value::WheelLevel(3));
            }
            assert!(writes.borrow().is_empty());
        }
    }
    assert_eq!(routes, 12);
    Ok(())
}

#[test]
fn naga_v2_resizes_the_live_table_and_keeps_its_stage_ids() {
    let stages = Control::Stages {
        tx: 0x1f,
        max: 30_000,
    };
    for (pid, first) in [(0xa7, 0), (0xa8, 1)] {
        assert!(PRODUCTS[&pid].controls.contains(&stages));
        let mut sim = Simulated::default();
        sim.values
            .insert((4, 6, 0, 0), vec![1, 1, 1, first, 3, 32, 3, 32, 0, 0]);
        let writes = sim.writes.clone();
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let one = stages.read(&mut link).unwrap();
        let five = Value::Stages {
            active: 5,
            count: 5,
            dpi: [
                [800, 800],
                [1000, 1200],
                [1600, 1600],
                [3200, 3200],
                [30_000, 100],
            ],
        };
        stages.change(&mut link, one, five).unwrap();
        assert!(stages.change(&mut link, one, five).is_err());
        stages.change(&mut link, five, one).unwrap();
        let log = writes.borrow();
        assert_eq!(log.len(), 2);
        assert_eq!(&log[0][..6], &[0x1f, 4, 6, 1, 5, 5]);
        assert_eq!(log[0].len(), 3 + 38);
        for (i, row) in log[0][6..].chunks_exact(7).enumerate() {
            assert_eq!(row[0], first + i as u8);
            assert_eq!(row[5..], [0, 0]);
        }
        assert_eq!(&log[1][..7], &[0x1f, 4, 6, 1, 1, 1, first]);
        assert_eq!(log[1][13..], [0; 28]);
    }
}

#[test]
fn stage_resize_requires_a_supported_pid_and_readback() {
    let stages = Control::Stages {
        tx: 0x1f,
        max: 30_000,
    };
    // BLE cannot resize. Both standard staged and Basic/Advanced mice
    // must reject a device that silently ignores the new table.
    for (pid, expected) in [(0xa7, 1), (0xa9, 0), (0xc7, 1), (0xd1, 1)] {
        let sim = Simulated {
            ignore_write: true,
            ..Default::default()
        };
        let writes = sim.writes.clone();
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let old = stages.read(&mut link).unwrap();
        let one = Value::Stages {
            active: 1,
            count: 1,
            dpi: [[800, 800], [0; 2], [0; 2], [0; 2], [0; 2]],
        };
        assert!(stages.change(&mut link, old, one).is_err());
        assert_eq!(writes.borrow().len(), expected, "{pid:04x}");
    }
}

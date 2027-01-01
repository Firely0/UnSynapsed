use super::*;

#[test]
fn kitty_and_barracuda_opt_in_only_to_supported_controls() {
    for pid in [0x5a4, 0x5b2, 0x5b3] {
        let product = &PRODUCTS[&pid];
        for s in [prompts::Setting::Microphone, prompts::Setting::Volume] {
            assert_eq!(product.controls.contains(&Control::Prompt(s)), pid != 0x5a4);
        }
        assert_eq!(
            product
                .controls
                .iter()
                .copied()
                .filter(|c| !matches!(
                    c,
                    Control::Valkyrie(_) | Control::PlaybackEq | Control::Prompt(_)
                ))
                .collect::<Vec<_>>(),
            [
                Control::Battery(31),
                Control::SilenceDetection,
                Control::SilenceTimeout
            ]
        );
        let mut l = fake(pid);
        assert_eq!(
            Control::Battery(31).read(&mut l).unwrap(),
            Value::Battery(63, crate::catalog::Charge::Known(true))
        );
        Control::SilenceTimeout
            .change(&mut l, Value::Sleep(900), Value::Sleep(1800))
            .unwrap();
    }
    assert!(audio::layout(0x5aa).is_none());
    assert!(matches!(
        &PRODUCTS[&0x5b6].controls[..],
        [
            Control::Brightness { zone: 0, .. },
            Control::PlaybackEq,
            Control::Valkyrie(valkyrie::Setting::NoiseKitty),
            Control::Sound(sound::Setting::Cosplay)
        ]
    ));
}

#[test]
fn clio_power_uses_speaker_reports_and_product_timeouts() {
    for (pid, timer) in [(0x570, 960u16), (0x5a2, 2400u16)] {
        let product = &PRODUCTS[&pid];
        let sim = speaker();
        let writes = sim.writes.clone();
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let rows = read_controls(product, &mut link);
        assert_eq!(rows.len(), if pid == 0x570 { 5 } else { 4 });
        assert_eq!(
            rows.contains(&(
                Control::Listening(listening::Field::BluetoothSwitch),
                Ok(Value::AudioMode(listening::Mode::Usb))
            )),
            pid == 0x570
        );
        assert!(rows.contains(&(
            Control::PlaybackEq,
            Ok(Value::SpeakerEq(speakers::Curve::Game))
        )));
        assert!(rows.contains(&(
            Control::Battery(31),
            Ok(Value::Battery(100, crate::catalog::Charge::Known(true)))
        )));
        assert!(rows.contains(&(Control::SilenceDetection, Ok(Value::Toggle(true)))));
        assert!(rows.contains(&(Control::SilenceTimeout, Ok(Value::Sleep(1200)))));
        assert!(writes.borrow().is_empty());
        Control::SilenceDetection
            .change(&mut link, Value::Toggle(true), Value::Toggle(false))
            .unwrap();
        Control::SilenceTimeout
            .change(&mut link, Value::Sleep(1200), Value::Sleep(timer))
            .unwrap();
        let [hi, lo] = timer.to_be_bytes();
        assert_eq!(
            *writes.borrow(),
            [vec![31, 7, 8, 0, 0, 0], vec![31, 7, 3, hi, lo]]
        );
        for invalid in [899, 901, 3601, 3660] {
            assert!(
                Control::SilenceTimeout
                    .change(&mut link, Value::Sleep(timer), Value::Sleep(invalid))
                    .is_err()
            );
        }
        if pid == 0x5a2 {
            assert!(
                Control::SilenceTimeout
                    .change(&mut link, Value::Sleep(timer), Value::Sleep(960))
                    .is_err()
            );
        }
        assert_eq!(writes.borrow().len(), 2);
        for reply in [vec![0, 1], vec![1, 1, 0], vec![0, 2, 0], vec![0, 0, 7]] {
            let mut sim = speaker();
            sim.values.insert((7, 8, 0, 0), reply);
            let writes = sim.writes.clone();
            link.io = Box::new(sim);
            assert!(
                Control::SilenceDetection
                    .change(&mut link, Value::Toggle(true), Value::Toggle(false))
                    .is_err()
            );
            assert!(writes.borrow().is_empty());
        }
    }
}

#[test]
fn blackshark_usb_variants_check_state_and_use_exact_selectors() {
    for pid in [0x57c, 0x57d, 0xa54, 0xa5b, 0x1022, 0x1021] {
        let p = &PRODUCTS[&pid];
        assert_eq!(p.interface, Some(0));
        let sim = headset();
        let log = sim.writes.clone();
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let rows = read_controls(p, &mut link);
        assert_eq!(rows.len(), 8);
        assert!(rows.iter().all(|(_, r)| r.is_ok()), "{rows:?}");
        assert!(rows.contains(&(
            Control::Battery(31),
            Ok(Value::Battery(63, crate::catalog::Charge::Known(true)))
        )));
        assert!(log.borrow().is_empty());
        for (c, old, new) in [
            (
                Control::Prompt(prompts::Setting::Microphone),
                Value::Toggle(false),
                Value::Toggle(true),
            ),
            (
                Control::DoNotDisturb,
                Value::Toggle(false),
                Value::Toggle(true),
            ),
            (
                Control::SilenceDetection,
                Value::Toggle(true),
                Value::Toggle(false),
            ),
            (
                Control::SilenceTimeout,
                Value::Sleep(900),
                Value::Sleep(2700),
            ),
        ] {
            assert!(rows.contains(&(c, Ok(old))));
            c.change(&mut link, old, new).unwrap();
            assert!(c.change(&mut link, old, new).is_err());
        }
        assert_eq!(
            *log.borrow(),
            [
                vec![31, 24, 16, 1, 0, 1],
                vec![31, 24, 5, 1, 1],
                vec![31, 7, 8, 0, 0],
                vec![31, 7, 3, 10, 140],
            ]
        );
    }
    for pid in [0x57b, 0xa53, 0xa56, 0x1023] {
        assert!(audio::layout(pid).is_none());
        assert!(PRODUCTS[&pid].interface.is_none());
    }
}

#[test]
fn blackshark_rejects_absent_reconnect_and_invalid_values_before_writing() {
    let mut sim = headset();
    sim.values.insert((0, 0x38, 0, 0), vec![0]);
    sim.values.insert((7, 0, 0, 0), vec![0, 101]);
    sim.values.insert((7, 8, 0, 0), vec![0, 2]);
    let log = sim.writes.clone();
    let mut link = Link {
        pid: 0x57d,
        io: Box::new(sim),
    };
    assert!(
        Control::DoNotDisturb
            .change(&mut link, Value::Toggle(false), Value::Toggle(true))
            .is_err()
    );
    link.pid = 0x57c;
    assert!(Control::Battery(31).read(&mut link).is_err());
    assert!(Control::SilenceDetection.read(&mut link).is_err());
    assert!(
        Control::SilenceTimeout
            .change(&mut link, Value::Sleep(900), Value::Sleep(901))
            .is_err()
    );
    assert!(log.borrow().is_empty());
}

#[test]
fn headset_assignments_check_the_active_field_and_preserve_neighbors() -> Result<()> {
    use headset::Setting::*;
    let mut routes = 0;
    for p in PRODUCTS.values() {
        let controls: Vec<_> = p
            .controls
            .iter()
            .copied()
            .filter(|s| matches!(s, Control::Headset(_)))
            .collect();
        if controls.is_empty() {
            continue;
        }
        routes += 1;
        let mut l = fake(p.pid);
        for &c in &controls {
            let Control::Headset(s) = c else {
                unreachable!()
            };
            let old = c.read(&mut l)?;
            let other: Vec<_> = controls
                .iter()
                .filter(|&&k| k != c)
                .map(|&k| Ok((k, k.read(&mut l)?)))
                .collect::<Result<_>>()?;
            assert!(c.change(&mut l, old, Value::Headset(s, 600)).is_err());
            let new = Value::Headset(
                s,
                match s {
                    Button => 1,
                    Roller => 47,
                    Single | Double | Hold => 255,
                    Dial => 18,
                    Cycle => 1,
                },
            );
            c.change(&mut l, old, new)?;
            assert!(c.change(&mut l, old, new).is_err());
            for (k, v) in other {
                assert_eq!(k.read(&mut l)?, v);
            }
            c.change(&mut l, new, old)?;
        }
    }
    assert_eq!(routes, 19);
    let mut l = fake(0x568);
    let dial = Control::Headset(Dial);
    let cycle = Control::Headset(Cycle);
    assert!(
        cycle
            .change(&mut l, Cycle.initial(), Value::Headset(Cycle, 2))
            .is_err()
    );
    cycle.change(&mut l, Cycle.initial(), Value::Headset(Cycle, 1))?;
    assert!(
        dial.change(&mut l, Dial.initial(), Value::Headset(Dial, 16))
            .is_err()
    );
    Ok(())
}

#[test]
fn recalling_custom_speaker_eq_confirms_a_selector_not_a_curve_upload() -> Result<()> {
    use speakers::Curve;
    let control = Control::PlaybackEq;
    for pid in [0x570, 0x5a2, 0xf66] {
        let mut sim = speaker();
        sim.values
            .insert((8, 4, 0, 0), vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        let writes = sim.writes.clone();
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let change = Change {
            pid,
            control,
            previous: control.read(&mut link)?,
            next: Value::SpeakerEq(Curve::RecallCustom),
        };
        control.change(&mut link, change.previous, change.next)?;
        let rows = vec![(control, Ok(control.read(&mut link)?))];
        assert_eq!(writes.borrow().as_slice(), [vec![31, 8, 2, 0, 16]]);
        assert_eq!(change.readback(&rows), Readback::Confirmed, "{pid:04X}");
        assert!(matches!(
            change.readback(&vec![(control, Ok(change.previous))]),
            Readback::Different { .. }
        ));
        let upload = Change {
            next: Value::SpeakerEq(Curve::Custom([0; 10])),
            ..change
        };
        assert!(matches!(upload.readback(&rows), Readback::Different { .. }));
    }
    Ok(())
}

#[test]
fn speaker_changes_guard_profile_preset_band_range_and_readback() -> Result<()> {
    use speakers::Curve;
    for pid in [0x570, 0x5a2, 0xf66] {
        let c = Control::PlaybackEq;
        assert!(PRODUCTS[&pid].controls.contains(&c));
        let sim = speaker();
        let writes = sim.writes.clone();
        let mut l = Link {
            pid,
            io: Box::new(sim),
        };
        let original = c.read(&mut l)?;
        assert_eq!(original, Value::SpeakerEq(Curve::Game));
        let mut next = [-7; 10];
        next[0] = 60;
        next[9] = -60;
        let edit = Value::SpeakerEq(Curve::Custom(next));
        assert!(
            c.change(&mut l, original, Value::SpeakerEq(Curve::Custom([61; 10])))
                .is_err()
        );
        assert!(writes.borrow().is_empty());
        c.change(&mut l, original, edit)?;
        assert_eq!(&writes.borrow()[0], &[31, 8, 2, 0, 16]);
        assert_eq!(
            &writes.borrow()[1],
            &[31, 8, 4, 0, 60, 249, 249, 249, 249, 249, 249, 249, 249, 196]
        );
        assert!(c.change(&mut l, original, edit).is_err());
        assert_eq!(writes.borrow().len(), 2);
        c.change(&mut l, edit, Value::SpeakerEq(Curve::Music))?;
        assert_eq!(&writes.borrow()[2], &[31, 8, 2, 0, 2]);
        use speakers::presets::{Action, Choice, Speaker};
        let action = Action {
            target: Speaker { pid, key: [1; 32] },
            choice: Choice::Down,
        };
        assert_eq!(action.switch(&mut l)?, edit);
        assert_eq!(&writes.borrow()[3..], &[vec![31, 8, 2, 0, 16]]);
        let mut sim = speaker();
        sim.values.insert((8, 4, 0, 0), vec![0; 10]);
        let writes = sim.writes.clone();
        let mut l = Link {
            pid,
            io: Box::new(sim),
        };
        assert!(c.change(&mut l, original, edit).is_err());
        assert_eq!(
            writes.borrow().as_slice(),
            [vec![31, 8, 2, 0, 16], vec![31, 8, 2, 0, 1]]
        );
        let mut sim = speaker();
        sim.values.insert((8, 2, 0, 0), vec![1, 1]);
        let writes = sim.writes.clone();
        let mut l = Link {
            pid,
            io: Box::new(sim),
        };
        assert!(c.change(&mut l, original, edit).is_err());
        assert!(writes.borrow().is_empty());
    }
    for pid in [0x532, 0x548, 0x55a, 0x55c, 0x5a3] {
        let c = Control::Subwoofer;
        assert!(PRODUCTS[&pid].controls.contains(&c));
        let mut l = fake(pid);
        let old = c.read(&mut l)?;
        assert!(c.change(&mut l, old, Value::Subwoofer(8)).is_err());
        c.change(&mut l, old, Value::Subwoofer(7))?;
        assert_eq!(
            Control::PlaybackEq.read(&mut l).is_ok(),
            matches!(pid, 0x548 | 0x55a | 0x55c)
        );
    }
    Ok(())
}

#[test]
fn first_edit_of_fixed_eq_verifies_custom_then_transfers_the_curve() -> Result<()> {
    for pid in [0x5a4, 0x5b6] {
        let sim = headset();
        let writes = sim.writes.clone();
        let mut l = Link {
            pid,
            io: Box::new(sim),
        };
        let c = Control::PlaybackEq;
        let old = c.read(&mut l)?;
        let mut gains = [0; 10];
        gains[3] = -4;
        let desired = Value::HeadphoneEq(valkyrie::Bank::named(pid, "Custom", gains).unwrap());
        c.change(&mut l, old, desired)?;
        assert_eq!(c.read(&mut l)?, desired);
        assert_eq!(writes.borrow().len(), 2);
        assert_eq!(writes.borrow()[0], [31, 24, 0, 0, 1, 0, 31]);
        assert_eq!(writes.borrow()[1][8], 132);
    }
    Ok(())
}

#[test]
fn valkyrie_microphone_and_equalizer_edits_are_model_and_bank_scoped() -> Result<()> {
    use valkyrie::{Bank, Setting};
    for pid in [
        0x57c, 0x57d, 0xa54, 0xa5b, 0x1021, 0x1022, 0x5b2, 0x5b3, 0x5a4, 0x5b6,
    ] {
        let sim = headset();
        let writes = sim.writes.clone();
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let c = Control::PlaybackEq;
        let initial = c.read(&mut link)?;
        let fixed = valkyrie::fixed(pid);
        assert_eq!(
            initial,
            Value::HeadphoneEq(Bank {
                index: 1,
                gains: (!fixed).then_some([0; 10])
            })
        );
        let name = if fixed { "Custom" } else { "Music" };
        let next = Value::HeadphoneEq(Bank::named(pid, name, [5; 10]).unwrap().selection());
        c.change(&mut link, initial, next)?;
        let active = c.read(&mut link)?;
        assert_eq!(
            active,
            Value::HeadphoneEq(Bank::named(pid, name, [0; 10]).unwrap())
        );
        assert_eq!(writes.borrow().len(), 1);
        assert!(c.change(&mut link, initial, next).is_err());
        let mut band = [6; 10];
        band[0] = -1;
        band[2] = -6;
        let edit = Value::HeadphoneEq(Bank::named(pid, name, band).unwrap());
        c.change(&mut link, active, edit)?;
        assert_eq!(
            writes.borrow()[1],
            vec![31, 24, 1, 0, 1, 129, 6, 134, 6, 6, 6, 6, 6, 6, 6]
        );
        assert!(Bank::named(pid, name, [7; 10]).is_none());
        assert_eq!(Bank::named(pid, "Custom", [0; 10]).is_some(), fixed);
        for &field in &PRODUCTS[&pid].controls {
            if let Control::Valkyrie(s) = field {
                let old = field.read(&mut link)?;
                let edit = match s {
                    Setting::Sidetone(n) => Value::MonitorLevel(n),
                    Setting::Monitoring => Value::Toggle(false),
                    _ => Value::Toggle(true),
                };
                field.change(&mut link, old, edit)?;
                assert_eq!(field.read(&mut link)?, edit);
            }
        }
    }
    let mut sim = headset();
    sim.values
        .insert((24, 1, 0, 0), vec![0, 1, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let mut link = Link {
        pid: 0x57c,
        io: Box::new(sim),
    };
    assert!(Control::PlaybackEq.read(&mut link).is_err());
    Ok(())
}

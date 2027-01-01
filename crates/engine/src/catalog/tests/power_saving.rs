use super::*;

#[test]
fn power_timers_change_only_the_visible_parameter() -> Result<()> {
    use timers::{Field, Range};
    let mut models = std::collections::BTreeSet::new();
    let mut routes = 0;
    for p in PRODUCTS.values() {
        let mut n = 0;
        for &c in &p.controls {
            let Control::Timer(field, tx) = c else {
                continue;
            };
            n += 1;
            let mut sim = Simulated::default();
            let writes = sim.writes.clone();
            sim.values.insert((7, 11, 0, 0), vec![0, 1, 1, 44, 36]);
            let mut link = Link {
                pid: p.pid,
                io: Box::new(sim),
            };
            let old = c.read(&mut link)?;
            let (next, frame) = match field {
                Field::GlobalDim | Field::Dim => {
                    (Value::Toggle(false), vec![tx, 7, 11, 0, 0, 1, 44, 36])
                }
                Field::DimTime(_) => (Value::Sleep(600), vec![tx, 7, 11, 0, 1, 2, 88, 36]),
                Field::Automatic => (Value::Toggle(false), vec![tx, 7, 8, 0, 0]),
                Field::SleepTime(_) => (Value::Sleep(900), vec![tx, 7, 3, 3, 132]),
            };
            assert!(field.accepts(field.base()) && field.accepts(next));
            assert!(!field.accepts(Value::Sleep(915)));
            if matches!(
                field,
                Field::DimTime(Range::Presets) | Field::SleepTime(Range::Presets)
            ) {
                assert!(!field.accepts(Value::Sleep(120)));
            }
            assert!(c.change(&mut link, old, Value::Sleep(119)).is_err());
            c.change(&mut link, old, next)?;
            assert!(c.change(&mut link, old, next).is_err());
            assert_eq!(writes.borrow().as_slice(), &[frame]);
        }
        if n != 0 {
            assert_eq!(
                n,
                if matches!(p.model, 0xf64 | 0xf66) {
                    let dim = Control::Timer(Field::GlobalDim, 0x1f);
                    assert_eq!(dim.tab_for(p.pid), "Lighting");
                    assert!(dim.live_only());
                    assert_eq!(saved::starting_value(p.pid, dim), None);
                    assert!(!saved::accepts(p.pid, dim.label(), Value::Toggle(true)));
                    1
                } else if matches!(p.model, 0x75 | 0x23e | 0xa22 | 0xa23) {
                    3
                } else {
                    4
                }
            );
            models.insert(p.model);
            routes += 1;
        }
    }
    assert_eq!((models.len(), routes), (20, 33));
    Ok(())
}

#[test]
fn smart_dimming_uses_the_actual_slot_and_production_decoder() -> Result<()> {
    for (pid, receiver, slot) in [
        (0xaa, None, 1),
        (0xab, Some((0xa4, false)), 1),
        (0xcd, None, 3),
    ] {
        for (raw, level) in [(0, 50), (1, 25), (2, 0)] {
            let mut sim = Simulated {
                receiver,
                ..Default::default()
            };
            sim.values.insert((5, 4, 0, 0), vec![slot]);
            sim.values.insert((7, 0x13, slot, 0), vec![slot, 0, 1]);
            let writes = sim.writes.clone();
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let c = Control::SmartDimming;
            let before = c.read(&mut link)?;
            assert_eq!(before, Value::SmartDimming(false, 25));
            let next = Value::SmartDimming(true, level);
            c.change(&mut link, before, next)?;
            assert_eq!(c.read(&mut link)?, next);
            assert_eq!(*writes.borrow(), [vec![0x1f, 7, 0x13, slot, 1, raw]]);
        }
    }
    Ok(())
}

#[test]
fn smart_dimming_cannot_follow_a_slot_switch_after_the_session_check() {
    let mut sim = Simulated::default();
    let writes = sim.writes.clone();
    sim.values.insert((5, 4, 0, 0), vec![1]);
    for slot in [1, 2] {
        sim.values.insert((7, 0x13, slot, 0), vec![slot, 0, 1]);
    }
    let pid = 0xcd;
    let control = Control::SmartDimming;
    let previous = Value::SmartDimming(false, 25);
    let link = Link {
        pid,
        io: switched(sim, [5, 0x84]),
    };
    let mut session = Session::from_controls(link, vec![(control, previous)], Some(1));
    session.3 = Some(smart_dimming::Review::read(&mut fake(pid)).unwrap().0);
    let result = session.apply(Change {
        pid,
        control,
        previous,
        next: Value::SmartDimming(true, 50),
    });
    assert!(writes.borrow().is_empty(), "must keep slot 1 pinned");
    assert!(result.is_err());
}

#[test]
fn dimming_requires_an_identity_for_a_replaceable_bank() -> Result<()> {
    let pid = 0x00cd;
    for profile_id in [[0; 16], [u8::MAX; 16]] {
        let mut sim = Simulated {
            profile_id: Some(profile_id),
            ..Default::default()
        };
        sim.values.insert((5, 4, 0, 0), vec![2]);
        sim.values.insert((7, 0x13, 2, 0), vec![2, 0, 1]);
        let writes = sim.writes.clone();
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let slot = onboard::polling_key(&mut link, 2)?;
        assert_eq!(slot.label, "Work");
        assert_eq!(slot.identity, Some(profile_id));
        let (_, rows, review) = verified_controls(&PRODUCTS[&pid], &mut link)?;
        assert!(review.is_none());
        assert!(
            rows.iter()
                .any(|(c, r)| *c == Control::SmartDimming && r.is_err())
        );
        let error = Control::SmartDimming
            .change(
                &mut link,
                Value::SmartDimming(false, 25),
                Value::SmartDimming(true, 50),
            )
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("identify the active onboard profile"),
            "{error:#}"
        );
        assert!(writes.borrow().is_empty());
    }
    Ok(())
}

#[test]
fn dimming_never_follows_a_replaced_profile_even_when_the_bank_and_name_match() -> Result<()> {
    struct Replaced {
        sim: Simulated,
        stale: std::rc::Rc<std::cell::Cell<bool>>,
        after_send: bool,
    }
    impl crate::link::Transport for Replaced {
        fn send(&mut self, data: &[u8; 90]) -> Result<()> {
            self.sim.send(data)?;
            if self.after_send && data[6..8] == [7, 0x13] {
                self.stale.set(true);
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut reply = self.sim.recv()?;
            if reply[6..11] == [5, 0x88, 2, 0, 0] && self.stale.replace(false) {
                // Report a replacement UUID only once. Generic retry
                // logic must not mistake the next response for success.
                reply[13] ^= 1;
                reply[88] = reply[2..88].iter().fold(0, |a, x| a ^ x);
            }
            Ok(reply)
        }
    }
    let pid = 0xcd;
    for after_send in [false, true] {
        let mut sim = Simulated::default();
        sim.values.insert((5, 4, 0, 0), vec![2]);
        sim.values.insert((7, 0x13, 2, 0), vec![2, 0, 1]);
        let writes = sim.writes.clone();
        let stale = std::rc::Rc::new(std::cell::Cell::new(false));
        let io = Box::new(Replaced {
            sim,
            stale: stale.clone(),
            after_send,
        });
        let mut link = Link { pid, io };
        let (slot, rows, review) = verified_controls(&PRODUCTS[&pid], &mut link)?;
        let control = Control::SmartDimming;
        let previous = Value::SmartDimming(false, 25);
        assert!(
            rows.iter()
                .any(|(c, v)| c == &control && v.as_ref() == Ok(&previous))
        );
        assert!(review.is_some());
        let mut session = Session::from_controls(link, vec![(control, previous)], slot);
        session.3 = review;
        stale.set(!after_send);
        let err = session
            .apply(Change {
                pid,
                control,
                previous,
                next: Value::SmartDimming(true, 50),
            })
            .unwrap_err();
        assert!(
            err.to_string().contains("active profile changed"),
            "{err:#}"
        );
        assert!(!stale.get());
        assert_eq!(writes.borrow().len(), usize::from(after_send));
    }
    Ok(())
}

#[test]
fn smart_dimming_rejects_invalid_replies_stale_targets_and_unverified_writes() {
    for (pid, bytes, expected) in [
        (0xaa, vec![2, 0, 1], 0),
        (0xaa, vec![1, 2, 1], 0),
        (0xaa, vec![1, 0, 3], 0),
        (0xaa, vec![1, 0], 0),
        (0xaa, vec![1, 0, 0], 0),
        (0xab, vec![1, 0, 1], 0),
        (0xaa, vec![1, 0, 1], 1),
    ] {
        let mut sim = Simulated {
            ignore_write: true,
            ..Default::default()
        };
        sim.values.insert((7, 0x13, 1, 0), bytes);
        let writes = sim.writes.clone();
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        assert!(
            Control::SmartDimming
                .change(
                    &mut link,
                    Value::SmartDimming(false, 25),
                    Value::SmartDimming(true, 50)
                )
                .is_err()
        );
        assert_eq!(writes.borrow().len(), expected);
    }
}

#[test]
fn invalid_dimming_replies_block_changes_and_write_ack_is_insufficient() {
    let field = Control::Timer(timers::Field::Dim, 0x1f);
    for (values, count) in [
        (vec![1, 1, 1, 44, 20], 0),
        (vec![0, 2, 1, 44, 20], 0),
        (vec![0, 1, 1, 44, 200], 0),
        (vec![0, 1, 1, 44, 20], 1),
    ] {
        let mut sim = Simulated {
            ignore_write: true,
            ..Default::default()
        };
        let writes = sim.writes.clone();
        sim.values.insert((7, 11, 0, 0), values);
        let mut link = Link {
            pid: 0x2b3,
            io: Box::new(sim),
        };
        assert!(
            field
                .change(&mut link, Value::Toggle(true), Value::Toggle(false))
                .is_err()
        );
        assert_eq!(writes.borrow().len(), count);
    }
}

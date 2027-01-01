//! Another editor can reuse a macro ID between two stored assignments.
use super::*;

#[derive(Clone, Copy, Debug)]
enum Change {
    Events,
    LastEvent,
    Metadata,
    Shorter,
    Removed,
    Renamed,
    Unnamed,
    Reordered,
    OnlySecond,
}

struct Replacement {
    inner: Box<dyn Transport>,
    after: [u8; 2],
    active: bool,
    change: Change,
}

impl Transport for Replacement {
    fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
        self.inner.send(packet)?;
        self.active |= packet[6..8] == self.after;
        Ok(())
    }

    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut reply = self.inner.recv()?;
        if self.active && reply[6] == 6 {
            match (self.change, reply[7]) {
                (Change::Events, 0x89) => {
                    // Identical ID, name, header, byte length and event count.
                    assert_eq!(reply[15..19], [1, 4, 2, 4]);
                    reply[15..19].copy_from_slice(&[1, 5, 2, 5]);
                }
                (Change::LastEvent, 0x89) if reply[10..14] == 4032_u32.to_be_bytes() => {
                    // Last key pair on the last page of a 4 KiB body.
                    assert_eq!(reply[75..79], [1, 4, 2, 4]);
                    reply[75..79].copy_from_slice(&[1, 5, 2, 5]);
                }
                (Change::Metadata, 0x8c) => reply[14] ^= 1,
                (Change::Shorter, 0x88) => reply[10..14].copy_from_slice(&4095_u32.to_be_bytes()),
                (Change::Removed, 0x80) => reply[8..10].fill(0),
                (Change::Renamed, 0x8c) => reply[34] ^= 1,
                (Change::Unnamed, 0x8c) => reply[34] = 0,
                (Change::Reordered, 0x8b) => reply[12..16].copy_from_slice(&[0, 2, 0, 1]),
                (Change::OnlySecond, 0x80) => reply[8..10].copy_from_slice(&[0, 1]),
                (Change::OnlySecond, 0x8b) => reply[12..14].copy_from_slice(&[0, 2]),
                _ => {}
            }
            reply[88] = reply[2..88].iter().fold(0, |a, b| a ^ b);
        }
        Ok(reply)
    }
}

#[test]
fn live_activation_rechecks_the_reviewed_copy_or_searches_the_new_directory() -> Result<()> {
    use crate::catalog::{
        buttons::live::Activation,
        units::{Scope, Unit},
    };
    let pid = 0x85;
    let unit = Unit::new(pid, b"mouse", 1);
    for change in [
        Change::Metadata,
        Change::Events,
        Change::Renamed,
        Change::Unnamed,
        Change::Removed,
        Change::OnlySecond,
        Change::Reordered,
    ] {
        let (mut link, state) = device(pid);
        let seq = Sequence {
            name: "Spell".into(),
            steps: vec![Step::Down(4), Step::Up(4)],
        };
        let (body, count) = seq.encode_and_count()?;
        for id in [1, 2] {
            link.upload_into(id, &seq, &body, count)?;
        }
        state.borrow_mut().writes.clear();
        // The input mode read comes after upload review and before live selection.
        link.io = Box::new(Replacement {
            inner: link.io,
            after: [0, 0x84],
            active: false,
            change,
        });
        let plan = local_activation::plan(pid, ["Button4", "Button5"], None, "Spell")?;
        let ticket = Activation::new(plan, unit, "Default".into());
        let mut applied = BTreeMap::new();
        let result = Scope::Device(unit).run(|| ticket.apply_on(link, &mut applied));
        let s = state.borrow();
        if matches!(change, Change::OnlySecond | Change::Reordered) {
            assert!(result?.is_none());
            assert_eq!(s.keys[&[0, 4, 0]][2..4], [0, 2]);
            assert_eq!(s.keys[&[0, 5, 1]][2..4], [0, 2]);
        } else {
            assert!(result.is_err(), "{change:?}");
            assert!(s.writes.is_empty(), "{change:?}");
            assert!(applied.is_empty());
        }
    }
    Ok(())
}

#[test]
fn live_macro_recheck_compares_legacy_delays_and_the_actual_requested_events() -> Result<()> {
    let (mut link, state) = device(0x85);
    let mut seq = Sequence {
        name: "Pause".into(),
        steps: vec![Step::Delay(1)],
    };
    // Equivalent to the editor's [17, 1] with an extra high byte.
    let stamp = link.upload_into(1, &seq, &[18, 0, 1], 1)?;
    state.borrow_mut().writes.clear();
    let plan = MacroPlan::review(
        &mut link,
        vec![seq.name.clone()],
        std::slice::from_ref(&seq),
    )?;
    let ids = link.macro_ids()?;
    let found = plan.recheck_match(&mut link, &ids, &seq)?.unwrap();
    assert_eq!(found, ResolvedMacro { id: 1, stamp });
    seq.steps[0] = Step::Delay(2);
    let ids = link.macro_ids()?;
    assert!(plan.recheck_match(&mut link, &ids, &seq).is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn a_macro_check_reads_all_events_unless_the_header_or_size_already_changed() -> Result<()> {
    let seq = Sequence {
        name: "Long".into(),
        steps: (0..1024)
            .flat_map(|_| [Step::Down(4), Step::Up(4)])
            .collect(),
    };
    let (bytes, count) = seq.encode_and_count()?;
    assert_eq!(bytes.len(), 4096);
    let mut counts = Vec::new();
    for change in [
        None,
        Some(Change::LastEvent),
        Some(Change::Shorter),
        Some(Change::Metadata),
    ] {
        let (mut link, state) = device(0xa7);
        let stamp = link.upload_into(1, &seq, &bytes, count)?;
        let expected = ResolvedMacro { id: 1, stamp };
        state.borrow_mut().writes.clear();
        if let Some(change) = change {
            link.io = Box::new(Replacement {
                inner: link.io,
                after: [6, 0x80],
                active: true,
                change,
            });
        }
        state.borrow_mut().requests.clear();
        let checked = expected.checked_id(&mut link);
        assert_eq!(checked.is_ok(), change.is_none());
        let s = state.borrow();
        assert!(s.writes.is_empty());
        counts.push(s.requests.len());
    }
    // Directory count + IDs, first header, size, 64 chunks, final header.
    assert_eq!(counts, [69, 69, 4, 3]);
    Ok(())
}

#[test]
fn a_replacement_during_event_reads_invalidates_discovery_and_confirmation() -> Result<()> {
    for review in [true, false] {
        let (mut link, state) = device(0xa7);
        let seq = macro_sample(link.pid).macros.remove(0);
        let (body, count) = seq.encode_and_count()?;
        let stamp = link.upload_into(1, &seq, &body, count)?;
        state.borrow_mut().writes.clear();
        link.io = Box::new(Replacement {
            inner: link.io,
            after: [6, 0x89],
            active: false,
            change: Change::Metadata,
        });
        let error = if review {
            MacroPlan::review(&mut link, vec![seq.name.clone()], &[seq]).unwrap_err()
        } else {
            ResolvedMacro { id: 1, stamp }
                .checked_id(&mut link)
                .unwrap_err()
        };
        assert!(error.to_string().contains("Macro changed while reading"));
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn each_stored_button_requires_the_reviewed_macro_after_an_earlier_set() -> Result<()> {
    for change in [Change::Events, Change::Metadata, Change::Removed] {
        for (upload, unchanged) in [(false, false), (true, false), (false, true)] {
            let (mut link, state) = device(0xa7);
            let mut source = macro_sample(link.pid);
            source.settings.clear();
            let first = source.layers[0]["side-3-KEY_1"].clone();
            source.layers[0].insert("side-3-KEY_2".into(), first);
            if !upload {
                let seq = &source.macros[0];
                let (bytes, count) = seq.encode_and_count()?;
                link.upload_into(1, seq, &bytes, count)?;
                state.borrow_mut().writes.clear();
            }
            let action = [3, 3, 0, 1, 1, 0, 0];
            let before = if unchanged { action } else { [0; 7] };
            state.borrow_mut().keys.insert([1, 65, 0], before.to_vec());
            let plan = Review::read(&mut link, source, 1)?;
            assert_eq!(plan.missing().count(), usize::from(upload));
            assert!(state.borrow().writes.is_empty());
            link.io = Box::new(Replacement {
                inner: link.io,
                after: [2, 12],
                active: false,
                change,
            });
            let result = plan.store(&mut link);
            if matches!(change, Change::Events) {
                assert_eq!(link.read_macro_body(1)?.steps, [Step::Down(5), Step::Up(5)]);
            }
            let error = result.unwrap_err();
            assert!(format!("{error:#}").contains("macro changed"), "{error:#}");
            let s = state.borrow();
            assert_eq!(s.keys[&[1, 64, 0]], action);
            assert_eq!(s.keys[&[1, 65, 0]], before);
            assert_eq!(s.keys[&[1, 65, 1]], [0; 7]);
            assert_eq!(s.writes.iter().filter(|&&(c, _)| c == 2).count(), 1);
            assert!(s.driver);
        }
    }
    Ok(())
}

#[test]
fn a_macro_replaced_before_confirmation_or_during_settings_cannot_be_assigned() -> Result<()> {
    for during_settings in [false, true] {
        let (mut link, state) = device(0xa7);
        let source = macro_sample(link.pid);
        let seq = &source.macros[0];
        let (bytes, count) = seq.encode_and_count()?;
        link.upload_into(1, seq, &bytes, count)?;
        state.borrow_mut().writes.clear();
        let plan = Review::read(&mut link, source, 1)?;
        link.io = Box::new(Replacement {
            inner: link.io,
            after: [4, 5],
            active: !during_settings,
            change: if during_settings {
                Change::Events
            } else {
                Change::Metadata
            },
        });
        let result = crate::simulation::with_control_links(vec![link], || {
            crate::catalog::Session::default()
                .memory(&Default::default(), Request::Store(Box::new(plan)))
        });
        let Err(error) = result else {
            panic!("Accepted a different macro")
        };
        assert!(format!("{error:#}").contains("Partial changes may remain"));
        let s = state.borrow();
        if during_settings {
            assert_eq!(s.writes, [(4, 5)]);
        } else {
            assert!(s.writes.is_empty());
        }
        assert!(s.driver);
    }
    Ok(())
}

#[test]
fn a_single_button_upload_rechecks_the_bank_and_target_after_scanning_references() -> Result<()> {
    struct Interruption {
        inner: Box<dyn Transport>,
        state: Rc<RefCell<State>>,
        scanned: bool,
        change: fn(&mut State),
    }
    impl Transport for Interruption {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            self.inner.send(packet)?;
            if packet[6..8] == [2, 0x8c] && packet[8] == 2 {
                self.scanned = true;
            }
            if self.scanned && packet[6..8] == [6, 0x8e] {
                self.scanned = false;
                (self.change)(&mut self.state.borrow_mut());
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.inner.recv()
        }
    }
    let changes: [fn(&mut State); 4] = [
        |s| s.slots.get_mut(&2).unwrap()[0] ^= 1,
        |s| s.keys.get_mut(&[0, 64, 0]).unwrap()[0] = 1,
        |s| {
            s.keys.insert([0, 64, 1], vec![2, 2, 0, 5, 0, 0, 0]);
        },
        |s| s.driver = !s.driver,
    ];
    for change in changes {
        let (mut link, state) = device(0xa7);
        state.borrow_mut().active = 2;
        state
            .borrow_mut()
            .slots
            .insert(2, onboard_meta::new_header("Work")?.to_vec());
        let target = buttons::Target {
            pid: link.pid,
            id: 64,
            shift: false,
        };
        let edit = buttons::Edit {
            old: [0; 7],
            binding: Binding::new(ActionKind::MacroRepeat),
            sequence: Some(macro_sample(link.pid).macros.remove(0)),
            profile: "Work".into(),
            overlay: None,
            upload: None,
        };
        let ticket = ButtonUpload::review(&mut link, target, &edit)?;
        link.io = Box::new(Interruption {
            inner: link.io,
            state: state.clone(),
            scanned: false,
            change,
        });
        let result = ticket.store(&mut link, target, &edit);
        assert!(
            state.borrow().writes.is_empty(),
            "unexpected writes {:?}",
            state.borrow().writes
        );
        assert!(result.is_err());
        assert!(link.macro_ids()?.is_empty());
    }
    Ok(())
}

#[test]
fn a_late_allocation_during_profile_validation_cannot_be_overwritten() -> Result<()> {
    let (mut link, state) = device(0xa7);
    let library = macro_sample(link.pid).macros;
    let plan = MacroPlan::review(&mut link, vec![library[0].name.clone()], &library)?;
    let inventory = inspect(&mut link)?;
    let other = Sequence {
        name: "Other".into(),
        steps: vec![Step::Down(5), Step::Up(5)],
    };
    let (bytes, count) = other.encode_and_count()?;
    // Rechecking a live profile can involve every key and its macro body.
    // A different editor claims the empty ID while those reads complete.
    let result = plan.resolve_checked(&mut link, &inventory, |link| {
        assert!(state.borrow().writes.is_empty());
        link.upload_into(1, &other, &bytes, count)?;
        state.borrow_mut().writes.clear();
        Ok(())
    });
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("Macro slots changed")
    );
    assert!(state.borrow().writes.is_empty());
    assert_eq!(link.read_macro_body(1)?, other);
    Ok(())
}

#[test]
fn a_button_upload_protects_present_and_dangling_macro_references() -> Result<()> {
    for present in [false, true] {
        let (mut link, state) = device(0xa7);
        let old = [3, 3, 0, 1, 1, 0, 0];
        state.borrow_mut().keys.insert([0, 64, 0], old.to_vec());
        let mut next = macro_sample(link.pid).macros.remove(0);
        if present {
            let (body, count) = next.encode_and_count()?;
            link.upload_into(1, &next, &body, count)?;
            state.borrow_mut().writes.clear();
        }
        next.steps.push(Step::Delay(50));
        let target = buttons::Target {
            pid: link.pid,
            id: 64,
            shift: false,
        };
        let edit = buttons::Edit {
            old,
            binding: Binding::new(ActionKind::MacroRepeat),
            sequence: Some(next.clone()),
            profile: "Work".into(),
            overlay: None,
            upload: None,
        };
        let ticket = ButtonUpload::review(&mut link, target, &edit)?;
        assert!(state.borrow().writes.is_empty());
        if present {
            assert_eq!(ticket.earlier(), [1]);
            state.borrow_mut().changed_macro = true;
            assert!(ticket.store(&mut link, target, &edit).is_err());
            assert!(state.borrow().writes.is_empty());
            assert_eq!(link.macro_ids()?, [1]);
        } else {
            assert!(ticket.earlier().is_empty());
            ticket.store(&mut link, target, &edit)?;
            assert_eq!(link.macro_ids()?, [2]);
            assert_eq!(link.read_macro_body(2)?, next);
        }
        assert_eq!(state.borrow().keys[&[0, 64, 0]], old);
    }
    Ok(())
}

#[test]
fn catalog_macro_checks_use_each_supported_route_without_mouse_sensor_reads() -> Result<()> {
    struct Reads {
        flash: Link,
        tx: u8,
    }
    impl Transport for Reads {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            assert_eq!(packet[1], self.tx);
            assert_eq!(packet[6], 6);
            assert!(packet[7] >= 128);
            match packet[7] {
                // Read names only up to the match and events only for that ID.
                0x8c => assert!(matches!(packet[8..10], [0, 1 | 2])),
                0x88 | 0x89 => assert_eq!(packet[8..10], [0, 2]),
                _ => {}
            }
            self.flash.io.send(packet)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.flash.io.recv()
        }
    }
    // Exercise the second name header and a second page of events.
    let seq = Sequence {
        name: "Wide name ".repeat(5),
        steps: (0..20).flat_map(|_| [Step::Down(4), Step::Up(4)]).collect(),
    };
    let other = Sequence {
        name: "Unrelated".into(),
        steps: seq.steps.clone(),
    };
    let (bytes, count) = seq.encode_and_count()?;
    let mut models = BTreeSet::new();
    for (&pid, spec) in ROUTES.iter().filter(|(_, s)| s.allows_macro_bindings()) {
        assert!(matches!(spec.protocol, "rz25" | "oled"));
        models.insert(PRODUCTS[&pid].model);
        let mut flash = crate::simulation::mock(false);
        flash.upload_into(1, &other, &bytes, count)?;
        let stamp = flash.upload_into(2, &seq, &bytes, count)?;
        flash.upload_into(3, &other, &bytes, count)?;
        let mut link = Link {
            pid,
            io: Box::new(Reads { flash, tx: spec.tx }),
        };
        let plan = MacroPlan::review(
            &mut link,
            vec![seq.name.clone()],
            std::slice::from_ref(&seq),
        )?;
        let expected = ResolvedMacro { id: 2, stamp };
        assert!(plan.matches(&[(seq.name.clone(), expected)].into()));
        assert_eq!(expected.checked_id(&mut link)?, 2);
    }
    assert_eq!(models.len(), 75);
    Ok(())
}

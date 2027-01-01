//! The second connection is the worker's fresh panel after the verified
//! write. Identical brightness on two slots must not hide a profile switch.
use super::*;
use crate::catalog::{Change, Control, Value, onboard, quick_lighting::Plan, units::Unit};
use crate::simulation::{dimming_mouse, keyboard, with_control_links};
use std::cell::Cell;

fn game_switch(pid: u16, from: Slot, target: Slot) -> Job {
    Job::Switch(profiles::Switch {
        pid,
        mouse: false,
        from: Some(from),
        target,
        temporary: true,
        resume_only: false,
        overlay: None,
        rule: None,
    })
}

#[test]
fn a_known_catalog_switch_is_rejected_before_releasing_newer_live_inputs() -> Result<()> {
    let current = Slot {
        id: 2,
        label: "Work".into(),
        identity: Some([4; 16]),
    };
    let link = dimming_mouse(current.clone(), false, |d| assert!(d[7] >= 128));
    let pid = link.pid;
    let unit = Unit::new(pid, b"game", 1);
    let mut state = Session {
        usb: vec![pid],
        arrivals: [(pid, unit)].into(),
        ..Default::default()
    };
    let panel = with_control_links(vec![link], || state.dispatch(Job::Inspect(pid)))?;
    assert!(matches!(panel, Reply::Controls(_, Ok(_))));
    for (from, accept) in [
        (Slot::named(1, "Default"), false),
        (
            Slot {
                identity: Some([5; 16]),
                ..current.clone()
            },
            false,
        ),
        (Slot::named(2, "Work"), true),
        (current, true),
    ] {
        let request = Request {
            id: RequestId(9),
            arrival: Some(unit),
            job: game_switch(pid, from, Slot::named(1, "Default")),
        };
        let rejected = Cell::new(false);
        let accepted = state.preflight(request, (false, 0), &|id, reply| {
            assert_eq!(id, RequestId(9));
            assert!(matches!(reply, Reply::Switched(Err(_))));
            assert!(!rejected.replace(true));
        });
        assert_eq!(
            accepted.is_some_and(|r| r.job.ends_clutch(crate::catalog::PRODUCTS[&pid].model)),
            accept
        );
        assert_eq!(rejected.get(), !accept);
    }
    Ok(())
}

#[test]
fn a_physical_change_discovered_by_a_game_switch_reaches_the_editor() -> Result<()> {
    for pid in [0x00a7, 0x028d] {
        let unit = Unit::new(pid, b"game", 1);
        let active = Rc::new(Cell::new(1));
        let writes = Writes::default();
        let link = || Link {
            pid,
            io: Box::new(RecordWrites(
                two_slot_mouse(active.clone(), false).io,
                writes.clone(),
            )),
        };
        let mut state = Session {
            usb: vec![pid],
            arrivals: [(pid, unit)].into(),
            ..Default::default()
        };
        let inv = onboard::inspect(&mut link())?;
        let first = inv.key(1)?;
        let second = inv.key(2)?;
        let events = RefCell::new(Vec::new());
        let dispatch = |state: &mut Session, job, opens| {
            with_control_links((0..opens).map(|_| link()).collect(), || {
                state
                    .dispatch_editor(job, &|r| events.borrow_mut().push(r))
                    .0
            })
        };
        dispatch(&mut state, Job::Memory(onboard::Request::Inspect(pid)), 1)?;
        active.set(2);
        assert!(matches!(
            dispatch(
                &mut state,
                game_switch(pid, first.clone(), second.clone()),
                1
            )?,
            Reply::Switched(Err(_))
        ));
        assert!(writes.borrow().is_empty());
        assert_eq!(state.extra.get(pid).physical_switch(), None);
        assert!(matches!(
            events.take().as_slice(),
            [Reply::CatalogSlot(p, 2, Some(key))] if *p == pid && key == &second
        ));
        let current = game_switch(pid, Slot::named(2, &second.label), first);
        assert!(matches!(
            dispatch(&mut state, current, 2)?,
            Reply::Switched(Ok(_))
        ));
        assert!(events.borrow().is_empty());
        assert_eq!(active.get(), 1);
        assert_eq!(*writes.borrow(), [[5, 4]]);
    }
    Ok(())
}

#[test]
fn a_reread_profile_header_cannot_confirm_a_different_bank_at_the_same_number() -> Result<()> {
    let reviewed = Slot {
        id: 2,
        label: "Work".into(),
        identity: Some([4; 16]),
    };
    for after in [
        reviewed.clone(),
        Slot {
            label: "Home".into(),
            ..reviewed.clone()
        },
        Slot {
            identity: Some([5; 16]),
            ..reviewed.clone()
        },
    ] {
        let writes = Rc::new(RefCell::new(Vec::new()));
        let seen = writes.clone();
        let first = dimming_mouse(reviewed.clone(), false, move |d| {
            if d[7] < 128 {
                seen.borrow_mut()
                    .push([d[1], d[6], d[7], d[8], d[9], d[10]]);
            }
        });
        let pid = first.pid;
        let headers = Rc::new(std::cell::Cell::new(0));
        let count = headers.clone();
        let panel = dimming_mouse(after.clone(), true, move |d| {
            assert!(d[7] >= 128);
            if d[6..11] == [5, 0x88, 2, 0, 0] {
                count.set(count.get() + 1);
            }
        });
        let mut state = Session::default();
        let events = RefCell::new(Vec::new());
        let reply = with_control_links(vec![first, panel], || -> Result<_> {
            let Reply::Controls(_, Ok(rows)) = state.dispatch(Job::Inspect(pid))? else {
                panic!("Missing initial controls")
            };
            let control = Control::SmartDimming;
            let previous = Value::SmartDimming(false, 25);
            assert!(rows.contains(&(control, Ok(previous))));
            state
                .extra
                .inspected(pid, true, &|r| events.borrow_mut().push(r));
            assert!(
                matches!(events.take().as_slice(), [Reply::CatalogSlot(_, 2, Some(key))] if key == &reviewed)
            );
            let job = Job::Change(Change {
                pid,
                control,
                previous,
                next: Value::SmartDimming(true, 25),
            });
            state
                .dispatch_editor(job, &|r| events.borrow_mut().push(r))
                .0
        })?;
        assert_eq!(*writes.borrow(), [[0x1f, 7, 0x13, 2, 1, 1]]);
        // Only the two checks surrounding the normal Smart Dimming GET.
        assert_eq!(headers.get(), 2);
        let Reply::Controls(_, result) = reply else {
            panic!("Wrong reply")
        };
        if reviewed == after {
            assert!(events.into_inner().is_empty());
            assert!(
                result
                    .unwrap()
                    .contains(&(Control::SmartDimming, Ok(Value::SmartDimming(true, 25))))
            );
        } else {
            assert!(result.is_err(), "Unexpected success for {after:?}");
            assert!(
                matches!(events.into_inner().as_slice(), [Reply::CatalogSlot(p, 2, Some(key))] if *p == pid && key == &after)
            );
        }
    }
    Ok(())
}

#[test]
fn a_new_slot_during_panel_refresh_cannot_confirm_an_edit() -> Result<()> {
    for quick in [false, true] {
        for after in [1, 2] {
            let writes = Rc::new(RefCell::new(Vec::new()));
            let seen = writes.clone();
            let first = keyboard(1, 127, move |d| {
                if d[7] < 128 {
                    seen.borrow_mut()
                        .push([d[1], d[6], d[7], d[8], d[9], d[10]]);
                }
            });
            let pid = first.pid;
            let panel = keyboard(after, 56, |d| {
                assert!(d[7] >= 128);
                assert_ne!(d[6..8], [5, 0x88], "no extra header read on refresh");
            });
            let mut state = Session::default();
            let events = RefCell::new(Vec::new());
            let (reply, control) = with_control_links(vec![first, panel], || -> Result<_> {
                let Reply::Controls(_, Ok(rows)) = state.dispatch(Job::Inspect(pid))? else {
                    panic!("Missing initial controls")
                };
                let actual = rows
                    .into_iter()
                    .filter_map(|(c, v)| Some((c, v.ok()?)))
                    .collect::<Vec<_>>();
                let plan = Plan::build(pid, &actual, Some(56), None)?;
                let [change] = plan.live_edits() else {
                    panic!("Expected one brightness control")
                };
                let control = change.control;
                assert!(matches!(control, Control::Brightness { .. }));
                assert_eq!(change.previous, Value::Brightness(127));
                let job = if quick {
                    Job::QuickLighting(plan)
                } else {
                    Job::Change(*change)
                };
                let reply = state
                    .dispatch_editor(job, &|r| events.borrow_mut().push(r))
                    .0?;
                Ok((reply, control))
            })?;
            assert_eq!(*writes.borrow(), [[0x1f, 15, 4, 1, 5, 56]]);
            let result = match reply {
                Reply::QuickLighting(p, None, result) if quick && p == pid => result,
                Reply::Controls(p, result) if !quick && p == pid => result,
                _ => panic!("Wrong reply"),
            };
            if after == 1 {
                assert!(events.borrow().is_empty());
                assert!(
                    result
                        .unwrap()
                        .iter()
                        .any(|(c, v)| matches!(c, Control::Brightness { .. })
                            && *v == Ok(Value::Brightness(56)))
                );
            } else {
                assert!(result.is_err(), "Slot {after} confirmed an edit of slot 1");
                assert!(
                    matches!(events.borrow().as_slice(), [Reply::CatalogSlot(p, 2, None)] if *p == pid)
                );
                let editor = state.extra.get(pid);
                assert_eq!(editor.observed(), Some((pid, after)));
                // Discarded rows must not authorize a second queued edit.
                assert!(
                    editor
                        .apply(Change {
                            pid,
                            control,
                            previous: Value::Brightness(56),
                            next: Value::Brightness(127),
                        })
                        .is_err()
                );
            }
        }
    }
    Ok(())
}

#[test]
fn a_transient_bank_cannot_confirm_a_keyboard_edit() -> Result<()> {
    struct BriefBank {
        io: Box<dyn Transport>,
        reads: u8,
    }
    impl Transport for BriefBank {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            assert!(d[7] >= 128);
            assert_ne!(d[6..10], [15, 0x84, 2, 5], "must not read the other slot");
            self.io.send(d)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut d = self.io.recv()?;
            if d[6..8] == [5, 0x84] {
                self.reads += 1;
                // Outer reads agree. The selector used for backlight belongs
                // to another slot only during this fresh panel read.
                if self.reads == 2 {
                    d[8] = 2;
                }
            }
            d[88] = d[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(d)
        }
    }
    for quick in [false, true] {
        let writes = Rc::new(std::cell::Cell::new(0usize));
        let count = writes.clone();
        let first = keyboard(1, 127, move |d| {
            if d[7] < 128 {
                assert_eq!(d[6..11], [15, 4, 1, 5, 56]);
                count.set(count.get() + 1);
            }
        });
        let pid = first.pid;
        let mut panel = keyboard(1, 80, |_| {});
        panel.io = Box::new(BriefBank {
            io: panel.io,
            reads: 0,
        });
        let mut state = Session::default();
        let (change, reply) = with_control_links(vec![first, panel], || -> Result<_> {
            let Reply::Controls(_, Ok(rows)) = state.dispatch(Job::Inspect(pid))? else {
                panic!()
            };
            let actual = rows
                .into_iter()
                .filter_map(|(c, v)| Some((c, v.ok()?)))
                .collect::<Vec<_>>();
            let plan = Plan::build(pid, &actual, Some(56), None)?;
            let change = plan.live_edits()[0];
            let job = if quick {
                Job::QuickLighting(plan)
            } else {
                Job::Change(change)
            };
            let reply = state.dispatch_editor(job, &|_| {}).0?;
            Ok((change, reply))
        })?;
        assert_eq!(writes.get(), 1);
        let result = match reply {
            Reply::Controls(_, rows) | Reply::QuickLighting(_, _, rows) => rows,
            _ => panic!(),
        };
        if let Ok(rows) = result {
            assert_eq!(
                change.readback(&rows),
                crate::catalog::Readback::Unavailable,
                "refresh confirmed another bank, quick={quick}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_partial_inspection_keeps_only_the_first_unavailable_controls_typed_status() -> Result<()> {
    struct RejectBacklight(Box<dyn Transport>, bool);
    impl Transport for RejectBacklight {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            assert!(d[7] >= 128);
            self.0.send(d)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut d = self.0.recv()?;
            if d[6..8] == [15, 0x84] {
                if d[8] != 0 && self.1 {
                    anyhow::bail!("private device status 4");
                }
                d[0] = if d[8] != 0 { 3 } else { 5 };
            }
            Ok(d)
        }
    }
    let mut state = Session::default();
    for private in [false, true] {
        let mut link = keyboard(2, 56, |_| {});
        let pid = link.pid;
        link.io = Box::new(RejectBacklight(link.io, private));
        let (reply, status, write) =
            with_control_links(vec![link], || state.dispatch_report(Job::Inspect(pid)));
        let Reply::Controls(_, Ok(rows)) = reply? else {
            panic!("expected partial read")
        };
        let first = rows.iter().find(|(_, v)| v.is_err()).unwrap();
        assert!(matches!(first.0, Control::Brightness { .. }), "{rows:?}");
        assert!(rows.iter().any(|(_, v)| v.is_ok()));
        assert!(write.is_none());
        assert_eq!(
            status.and_then(|s| s.code_for(pid)),
            (!private).then_some(3),
            "{rows:?}"
        );
    }
    Ok(())
}

#[test]
fn unchanged_rule_targets_and_eq_order_do_not_claim_a_set_during_refresh() -> Result<()> {
    use crate::catalog::{
        Readback,
        bands::order::Edit,
        listening::{Field, Mode},
    };
    struct Panel([u8; 90], [u8; 2], Rc<std::cell::Cell<bool>>);
    impl Transport for Panel {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            let op = [d[6], d[7]];
            if d[7] < 128 {
                assert_eq!(&d[6..11], &[3, 0, 1, 8, 1]);
                assert!(!self.2.replace(true), "unexpected repeat SET");
            }
            if op == self.1 {
                anyhow::bail!("read timed out")
            }
            let i = d[8];
            let data: &[u8] = match op {
                [5, 0x84] => &[1],
                [3, 0] | [3, 0x80] => &[1, 8, u8::from(self.2.get())],
                [24, 0x8e] => &[1, 0],
                [24, 0xe0] => &[
                    i,
                    i,
                    1,
                    u8::from(i == 0),
                    [0, 1, 2, 3, 10, 11, 12, 13, 14][usize::from(i)],
                    0,
                ],
                [24, 0x95] => &[i, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                _ => &[],
            };
            let mut b = [0; 90];
            b[0] = 2;
            b[1] = d[1];
            b[5] = data.len() as u8;
            b[6..8].copy_from_slice(&op);
            b[8..8 + data.len()].copy_from_slice(data);
            b[88] = b[2..88].iter().fold(0, |a, b| a ^ b);
            self.0 = b;
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.0)
        }
    }
    let game = Control::GameMode { live: false };
    let latency = Control::Listening(Field::Latency);
    for (pid, control, rule, fail, sent) in [
        (0x0228, game, Some(Value::GameOnly), [5, 0x84], false),
        (0x0228, game, Some(Value::GameOnly), [5, 0x84], true),
        (0x0228, game, Some(Value::GameOnly), [3, 0x80], false),
        (
            0x0576,
            latency,
            Some(Value::AudioMode(Mode::Smart)),
            [24, 0x8e],
            false,
        ),
        (0x0576, Control::PlaybackEq, None, [24, 0xe0], false),
    ] {
        let changed = Rc::new(std::cell::Cell::new(false));
        let link = |fail| Link {
            pid,
            io: Box::new(Panel([0; 90], fail, changed.clone())),
        };
        let mut links = vec![link([0; 2])];
        if rule.is_some() {
            links.push(link([0; 2]));
        }
        links.push(link(fail));
        let mut state = Session::default();
        with_control_links(links, || -> Result<()> {
            let Reply::Controls(_, Ok(rows)) = state.dispatch(Job::Inspect(pid))? else {
                panic!()
            };
            let initial = rows
                .iter()
                .find(|(c, _)| *c == control)
                .unwrap()
                .1
                .clone()
                .unwrap();
            let select = |previous, next| Change {
                pid,
                control,
                previous,
                next,
            };
            let change = if let Some(rule) = rule {
                let Reply::Controls(_, Ok(rows)) =
                    state.dispatch(Job::Change(select(initial, rule)))?
                else {
                    panic!()
                };
                assert!(rows.contains(&(control, Ok(rule))));
                // Invalid selection leaves the original rule active.
                let rejected = select(rule, Value::Brightness(1));
                let (reply, _, marker) = state.dispatch_editor(Job::Change(rejected), &|_| {});
                assert!(matches!(reply?, Reply::Controls(_, Err(_))));
                assert_eq!(marker, Some(WriteEvidence::NotSent));
                select(rule, if sent { Value::Toggle(true) } else { initial })
            } else {
                // Dropping the first preset back in its current position
                // leaves the complete table and active preset untouched.
                select(
                    initial,
                    Value::StoreEq(Edit::Place {
                        id: 0,
                        enabled: true,
                        before: Some(1),
                    }),
                )
            };
            let (reply, _, write) = state.dispatch_editor(Job::Change(change), &|_| {});
            let Reply::Controls(_, result) = reply? else {
                panic!()
            };
            assert_eq!(changed.get(), sent);
            if fail == [5, 0x84] {
                assert!(result.is_err());
                assert_eq!(write, Some(WriteEvidence::RuleStopped { sent }));
            } else {
                assert_eq!(change.readback(&result.unwrap()), Readback::Unavailable);
                assert_eq!(write, Some(WriteEvidence::NotSent), "{control:?}");
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn stages_preflight_distinguishes_stale_from_lost_ack() -> Result<()> {
    struct Stages {
        base: Box<dyn Transport>,
        reads: u8,
        stale: bool,
        writes: Rc<std::cell::Cell<usize>>,
    }
    impl Transport for Stages {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            if d[7] < 128 {
                assert_eq!(d[6..11], [4, 6, 1, 2, 2]);
                self.writes.set(self.writes.get() + 1);
                anyhow::bail!("simulated lost ACK");
            }
            self.base.send(d)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut d = self.base.recv()?;
            if d[6..8] == [4, 0x86] {
                self.reads += 1;
                d[5] = 17;
                let active = if self.stale && self.reads > 1 { 2 } else { 1 };
                d[8..25]
                    .copy_from_slice(&[1, active, 2, 0, 3, 32, 3, 32, 0, 0, 1, 6, 64, 6, 64, 0, 0]);
                d[88] = d[2..88].iter().fold(0, |a, b| a ^ b);
            }
            Ok(d)
        }
    }
    for stale in [false, true] {
        let mut first = dimming_mouse(
            Slot {
                id: 1,
                label: "Work".into(),
                identity: Some([1; 16]),
            },
            false,
            |_| {},
        );
        let pid = first.pid;
        let writes = Rc::new(std::cell::Cell::new(0usize));
        first.io = Box::new(Stages {
            base: first.io,
            reads: 0,
            stale,
            writes: writes.clone(),
        });
        let mut state = Session::default();
        let (reply, _, evidence) = with_control_links(vec![first], || {
            let Reply::Controls(_, Ok(rows)) = state.dispatch(Job::Inspect(pid)).unwrap() else {
                panic!()
            };
            let (control, value) = rows
                .iter()
                .find(|(c, _)| matches!(c, Control::Stages { .. }))
                .unwrap();
            let previous = *value.as_ref().unwrap();
            let Value::Stages { dpi, count, .. } = previous else {
                panic!()
            };
            state.dispatch_editor(
                Job::Change(Change {
                    pid,
                    control: *control,
                    previous,
                    next: Value::Stages {
                        dpi,
                        count,
                        active: 2,
                    },
                }),
                &|_| {},
            )
        });
        let Reply::Controls(_, Err(message)) = reply? else {
            panic!()
        };
        assert_eq!(writes.get(), usize::from(!stale), "{message}");
        assert_eq!(
            evidence,
            stale.then_some(WriteEvidence::NotSent),
            "{message}"
        );
    }
    Ok(())
}

#[test]
fn smart_dimming_preflight_and_partial_save_keep_their_actual_progress() -> Result<()> {
    struct Dimming {
        inner: Box<dyn Transport>,
        stale: bool,
        seen: bool,
        sent: Rc<std::cell::Cell<bool>>,
    }
    impl Transport for Dimming {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            if d[7] < 128 {
                assert_eq!(d[6..11], [7, 0x13, 2, 1, 1]);
                assert!(!self.sent.replace(true), "unexpected repeat SET");
            }
            self.inner.send(d)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut d = self.inner.recv()?;
            if d[6..8] == [7, 0x93] && self.stale && std::mem::replace(&mut self.seen, true) {
                // A different level on the preflight read prevents a write.
                d[10] = 2;
            } else if d[6..11] == [5, 0x88, 2, 0, 0] && self.sent.get() {
                // Same slot number but a different header after SET.
                d[13] ^= 1;
            }
            d[88] = d[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(d)
        }
    }
    for stale in [true, false] {
        let mut link = dimming_mouse(
            Slot {
                id: 2,
                label: "Work".into(),
                identity: Some([1; 16]),
            },
            false,
            |_| {},
        );
        let pid = link.pid;
        let sent = Rc::new(std::cell::Cell::new(false));
        link.io = Box::new(Dimming {
            inner: link.io,
            stale,
            seen: false,
            sent: sent.clone(),
        });
        let mut state = Session::default();
        let (result, _, evidence) = with_control_links(vec![link], || {
            let Reply::Controls(_, Ok(rows)) = state.dispatch(Job::Inspect(pid)).unwrap() else {
                panic!()
            };
            let control = Control::SmartDimming;
            let previous = Value::SmartDimming(false, 25);
            assert!(rows.contains(&(control, Ok(previous))));
            state.dispatch_editor(
                Job::Change(Change {
                    pid,
                    control,
                    previous,
                    next: Value::SmartDimming(true, 25),
                }),
                &|_| {},
            )
        });
        let Reply::Controls(_, Err(reason)) = result? else {
            panic!()
        };
        assert_eq!(sent.get(), !stale, "{reason}");
        assert_eq!(
            evidence,
            Some(if stale {
                WriteEvidence::NotSent
            } else {
                WriteEvidence::Sent
            }),
            "{reason}"
        );
    }
    Ok(())
}

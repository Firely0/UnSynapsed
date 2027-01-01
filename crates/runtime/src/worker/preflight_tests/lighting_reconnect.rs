//! Lighting permission can change after a reconnect request was queued
//! or during the device reads that normally precede a write.
use super::*;
use crate::catalog::{
    Control, Value, quick_lighting::Plan, restore, saved::setting_key, units::Unit,
};
use crate::simulation::{keyboard, with_control_links};
use std::cell::Cell;

const KEYBOARD: u16 = 0x0228;

fn restore_level(unit: Unit, include_game_mode: bool) -> Job {
    let control = *crate::catalog::PRODUCTS[&unit.pid]
        .controls
        .iter()
        .find(|c| {
            matches!(
                c,
                Control::Brightness {
                    extended: true,
                    zone: 5,
                    ..
                }
            )
        })
        .unwrap();
    let mut book = crate::product::Profiles::default();
    let level = Value::Brightness(56);
    let key = setting_key(control);
    let mut settings = BTreeMap::from([(key, level)]);
    if include_game_mode {
        let mode = *crate::catalog::PRODUCTS[&unit.pid]
            .controls
            .iter()
            .find(|c| matches!(c, Control::GameMode { .. }))
            .unwrap();
        settings.insert(setting_key(mode), Value::Toggle(false));
    }
    let saved = restore::Saved {
        slot: restore::multi_slot(unit.pid).then(|| Slot {
            id: 2,
            label: "Work".into(),
            identity: Some([2; 16]),
        }),
        values: settings
            .iter()
            .map(|(k, &v)| (k.clone(), restore::Target::Setting(v)))
            .collect(),
        ..Default::default()
    };
    book.settings
        .entry(book.selected.clone())
        .or_default()
        .insert(unit.pid, settings);
    Job::RestoreSettings(Box::new(
        restore::Request::from_profile(unit, &saved, Some(&book), &[], None).unwrap(),
    ))
}

fn revoke_on_read(state: &Session, armed: Rc<Cell<bool>>) -> Link {
    let blocked = state.lighting_revoked.clone();
    keyboard(2, 127, move |d| {
        if armed.get() {
            assert!(d[7] >= 128, "SET after opt-out: {:02X?}", &d[6..11]);
            blocked.store(true, Ordering::Release);
        }
    })
}

#[test]
fn opt_out_during_reconnect_cancels_the_pending_backlight_write() -> Result<()> {
    let unit = Unit::new(KEYBOARD, b"desk", 2);
    // First reading is discovery. Second is the comparison inside apply.
    for revoke_at in [1, 2] {
        let mut state = Session::default();
        state.usb.push(unit.pid);
        state.arrivals.insert(unit.pid, unit);
        let blocked = state.lighting_revoked.clone();
        let mut reads = 0;
        let link = keyboard(2, 127, move |d| {
            assert!(d[7] >= 128, "Unexpected lighting SET");
            if d[6..10] == [15, 0x84, 2, 5] {
                reads += 1;
                if reads == revoke_at {
                    blocked.store(true, Ordering::Release);
                }
            }
        });
        let job = restore_level(unit, false);
        state.before_lighting_change(&job)?;
        let reply = with_control_links(vec![link], || {
            state.dispatch_editor(job, &|_| unreachable!()).0
        })?;
        assert!(state.lighting_revoked.load(Ordering::Acquire));
        let Reply::SettingsRestored(u, result, None) = reply else {
            panic!("Missing restore completion")
        };
        assert_eq!(u, unit);
        if revoke_at == 1 {
            assert_eq!(result.unwrap(), 0);
        } else {
            assert!(result.unwrap_err().contains(scenes::MANAGEMENT_DISABLED));
        }
    }
    Ok(())
}

#[test]
fn a_lighting_opt_out_preserves_the_nonlighting_part_of_a_reconnect() -> Result<()> {
    let unit = Unit::new(KEYBOARD, b"desk", 2);
    let mut state = Session::default();
    state.usb.push(unit.pid);
    state.arrivals.insert(unit.pid, unit);
    state.manage_lighting(false);
    for mixed in [false, true] {
        let links = mixed
            .then(|| keyboard(2, 127, |d| assert!(d[7] >= 128)))
            .into_iter()
            .collect();
        let job = restore_level(unit, mixed);
        state.before_lighting_change(&job)?;
        let reply =
            with_control_links(links, || state.dispatch_editor(job, &|_| unreachable!()).0)?;
        assert!(matches!(reply, Reply::SettingsRestored(u, Ok(0), None) if u == unit));
        assert!(state.lighting_disabled);
    }
    Ok(())
}

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
#[test]
fn pending_sleep_preserves_non_lighting_settings_and_reports_deferred_rules() -> Result<()> {
    use scenes::adaptive;
    let unit = Unit::new(KEYBOARD, b"desk", 2);
    let mut state = Session {
        usb: vec![unit.pid],
        arrivals: [(unit.pid, unit)].into(),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    {
        // An unrelated mouse already requested the shared logind delay.
        let post = state.adaptive.simulate_power();
        let (delay, _) = std::os::unix::net::UnixStream::pair()?;
        post(Some(delay.into()));
        state
            .adaptive
            .power_event(&mut state.panels, false, true, |_| {})?;
    }
    #[cfg(any(windows, target_os = "macos"))]
    state
        .adaptive
        .desktop_power_event(&mut state.panels, true, false, false)?;
    assert!(state.adaptive.power_preparing());
    for (mixed, skipped) in [(false, true), (true, true), (true, false)] {
        let inspected = Rc::new(Cell::new(false));
        let read = inspected.clone();
        let links = mixed
            .then(|| {
                keyboard(2, 127, move |d| {
                    assert!(d[7] >= 128, "SET during reconnect");
                    // A mixed restore reads the device once to verify its profile.
                    // The lighting-only case gets no simulated connection at all.
                    if d[6..8] == [3, 0x80] {
                        read.set(true);
                    }
                })
            })
            .into_iter()
            .collect();
        let mut job = restore_level(unit, mixed);
        let Job::RestoreSettings(request) = &mut job else {
            unreachable!()
        };
        if skipped {
            request.rules.lighting = Some(adaptive::Settings {
                profile: "Work".into(),
                slot: request.rules.slot.clone(),
                options: adaptive::Options {
                    sleep: true,
                    ..Default::default()
                },
            });
        } else {
            assert!(request.skip_lighting());
        }
        state.before_lighting_change(&job)?;
        let reply =
            with_control_links(links, || state.dispatch_editor(job, &|_| unreachable!()).0)?;
        let Reply::SettingsRestored(u, result, None) = reply else {
            panic!("Missing restore completion")
        };
        assert_eq!(u, unit);
        assert_eq!(
            result,
            if skipped {
                Err(LIGHTING_PAUSED.to_owned())
            } else {
                Ok(0)
            }
        );
        assert_eq!(inspected.get(), mixed);
        assert!(state.adaptive.status().is_empty());
    }
    Ok(())
}

#[test]
fn stale_brightness_rearms_only_the_same_panel_without_applying_a_draft() -> Result<()> {
    use crate::catalog::WriteEvidence;
    for (quick, slot) in [(true, 2), (false, 2), (true, 3)] {
        let mut state = Session::default();
        let link = |slot, level| {
            keyboard(slot, level, |d| {
                assert!(d[7] >= 128, "unexpected lighting SET")
            })
        };
        with_control_links(
            vec![link(2, 127), link(2, 90), link(slot, 91)],
            || -> Result<()> {
                let Reply::Controls(_, Ok(rows)) = state.dispatch(Job::Inspect(KEYBOARD))? else {
                    panic!("Missing keyboard controls")
                };
                let values = rows
                    .into_iter()
                    .filter_map(|(c, v)| Some((c, v.ok()?)))
                    .collect::<Vec<_>>();
                let plan = Plan::build(KEYBOARD, &values, Some(56), None)?;
                let control = plan.live_edits()[0].control;
                // Another read observed a new level after the slider gesture began.
                state.dispatch(Job::Inspect(KEYBOARD))?;
                let job = if quick {
                    Job::QuickLighting(plan)
                } else {
                    Job::Change(plan.live_edits()[0])
                };
                state.before_lighting_change(&job)?;
                let switched = Cell::new(false);
                let (reply, _, write) = state.dispatch_editor(job, &|reply| {
                    assert!(matches!(reply, Reply::CatalogSlot(KEYBOARD, 3, _)));
                    switched.set(true);
                });
                assert_eq!(write, Some(WriteEvidence::NotSent));
                let Reply::RefreshedAfterError(KEYBOARD, rows, message) = reply? else {
                    panic!("A stale gesture must leave the editor usable")
                };
                assert!(message.contains("Lighting changed since the last read"));
                assert_eq!(switched.get(), slot != 2);
                if slot == 2 {
                    assert!(rows.contains(&(control, Ok(Value::Brightness(91)))));
                } else {
                    assert!(rows.is_empty());
                }
                Ok(())
            },
        )?;
    }
    Ok(())
}

#[test]
fn opt_out_during_editor_preflight_cancels_direct_and_quick_lighting_writes() -> Result<()> {
    for quick in [false, true] {
        let mut state = Session::default();
        let armed = Rc::new(Cell::new(false));
        let link = revoke_on_read(&state, armed.clone());
        with_control_links(vec![link], || -> Result<()> {
            let Reply::Controls(_, Ok(rows)) = state.dispatch(Job::Inspect(KEYBOARD))? else {
                panic!("Missing keyboard controls")
            };
            let values = rows
                .into_iter()
                .filter_map(|(c, v)| Some((c, v.ok()?)))
                .collect::<Vec<_>>();
            let plan = Plan::build(KEYBOARD, &values, Some(56), None)?;
            let job = if quick {
                Job::QuickLighting(plan)
            } else {
                Job::Change(plan.live_edits()[0])
            };
            state.before_lighting_change(&job)?;
            armed.set(true);
            let reply = state.dispatch_editor(job, &|_| unreachable!()).0?;
            assert!(state.lighting_revoked.load(Ordering::Acquire));
            assert!(matches!(
                reply,
                Reply::Controls(_, Err(_)) | Reply::QuickLighting(_, _, Err(_))
            ));
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn keyboard_shortcuts_pin_the_direct_or_paired_usb_arrival() {
    use crate::catalog::units::selected;
    for (pid, master) in [(0x02b7, 0x02b7), (KEYBOARD, KEYBOARD), (0x025c, DOCK)] {
        let unit = Unit::new(master, b"original", 1);
        let mut state = Session {
            usb: vec![master],
            arrivals: BTreeMap::from([(master, unit)]),
            ..Default::default()
        };
        if master != pid {
            state.radios.insert(pid, master);
        }
        let request = |arrival| {
            let job = Job::Backlight(
                backlight::Request {
                    pid,
                    action: backlight::Action::Up,
                    expected: None,
                    identity: None,
                },
                ShortcutPress {
                    at: DevicePress::Key(PressTime::now()),
                    generation: 0,
                },
            );
            assert_eq!(job.arrival_pid(), Some(pid));
            assert_eq!(job.lighting_pid(None), Some(pid));
            Request {
                id: RequestId(1),
                job,
                arrival,
            }
        };
        let current = request(state.arrival(pid));
        assert!(state.current_request(&current));
        on_unit(current.arrival, || assert_eq!(selected(), Some(unit)));
        let rejected = |state: &Session, arrival| {
            with_control_links(vec![], || {
                assert!(
                    state
                        .preflight(request(arrival), (false, 0), &|_, reply| {
                            assert!(matches!(reply, Reply::Backlight(p, Err(_)) if p == pid))
                        })
                        .is_none()
                );
            });
        };
        rejected(&state, None);
        rejected(&state, Some(Unit::new(master, b"second", 1)));
        state.usb.push(pid);
        rejected(&state, Some(unit));
        state.usb.pop();
        state
            .arrivals
            .insert(master, Unit::new(master, b"original", 2));
        rejected(&state, Some(unit));
        state.arrivals.remove(&master);
        rejected(&state, Some(unit));
    }
}

#[test]
fn a_power_change_during_the_last_keyboard_read_cancels_only_the_shortcut() -> Result<()> {
    let unit = Unit::new(KEYBOARD, b"keyboard", 1);
    for (identity, interrupted, opt_out) in [
        (None, true, false),
        (Some([2; 16]), true, false),
        (Some([2; 16]), false, true),
        (Some([2; 16]), false, false),
    ] {
        let mut state = Session::default();
        state.usb.push(KEYBOARD);
        state.arrivals.insert(KEYBOARD, unit);
        let reads = Rc::new(Cell::new(0));
        let writes = Rc::new(Cell::new(0));
        let observed = reads.clone();
        let sent = writes.clone();
        let link = keyboard(2, 127, move |d| {
            if d[6..10] == [15, 0x84, 2, 5] {
                observed.set(observed.get() + 1);
            } else if d[7] < 128 {
                sent.set(sent.get() + 1);
            }
        });
        let request = backlight::Request {
            pid: KEYBOARD,
            action: backlight::Action::Toggle,
            expected: Some(2),
            identity,
        };
        // Dispatch already began. A slow awake read can outlast the queue limit.
        let press = DevicePress::Key((Instant::now() - Duration::from_secs(1)).into());
        let job = Job::Backlight(
            request,
            ShortcutPress {
                at: press,
                generation: 7,
            },
        );
        state.before_lighting_change(&job)?;
        let current = reads.clone();
        let revoked = state.lighting_revoked.clone();
        let reply = on_unit(Some(unit), || {
            with_control_links(vec![link], || {
                state
                    .dispatch_with_power(job, &|_| unreachable!(), move |received| {
                        assert_eq!(received.at, press);
                        assert_eq!(received.generation, 7);
                        if opt_out {
                            // The UI can revoke lighting while the listener is draining.
                            revoked.store(true, Ordering::Release);
                        }
                        !interrupted || current.get() < 2
                    })
                    .0
            })
        })?;
        let cancelled = interrupted || opt_out;
        assert_eq!(writes.get(), usize::from(!cancelled));
        assert_eq!(reads.get(), if cancelled { 2 } else { 3 });
        assert!(
            matches!(reply, Reply::Backlight(KEYBOARD, result) if result.is_err() == cancelled)
        );
    }
    Ok(())
}

#[test]
fn opt_out_during_shortcut_read_cancels_the_toggle() -> Result<()> {
    let mut state = Session::default();
    let unit = Unit::new(KEYBOARD, b"keyboard", 1);
    state.usb.push(KEYBOARD);
    state.arrivals.insert(KEYBOARD, unit);
    let link = revoke_on_read(&state, Rc::new(Cell::new(true)));
    let job = Job::Backlight(
        backlight::Request {
            pid: KEYBOARD,
            action: backlight::Action::Toggle,
            expected: Some(2),
            identity: None,
        },
        ShortcutPress {
            at: DevicePress::Key(PressTime::now()),
            generation: 0,
        },
    );
    state.before_lighting_change(&job)?;
    let reply = on_unit(Some(unit), || {
        with_control_links(vec![link], || {
            state.dispatch_editor(job, &|_| unreachable!()).0
        })
    })?;
    assert!(state.lighting_revoked.load(Ordering::Acquire));
    assert!(matches!(reply, Reply::Backlight(KEYBOARD, Err(_))));
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_reconnect_honors_the_windows_owner_without_opening_a_lighting_connection() -> Result<()> {
    use crate::catalog::dynamic_lighting::Owner;
    let pid = 0x024e;
    let unit = Unit::new(pid, b"keyboard", 2);
    let mut state = Session::default();
    state.usb.push(pid);
    state.arrivals.insert(pid, unit);
    for owner in [Owner::Windows, Owner::Unverified] {
        state.owners.insert(pid, owner);
        let job = restore_level(unit, false);
        state.before_lighting_change(&job)?;
        let reply =
            with_control_links(vec![], || state.dispatch_editor(job, &|_| unreachable!()).0)?;
        assert!(matches!(reply, Reply::SettingsRestored(u, Ok(0), None) if u == unit));
        assert_eq!(state.owners[&pid], owner);
    }
    Ok(())
}

#[test]
fn lighting_handoff_rejects_display_pushes_but_allows_stopping() -> Result<()> {
    use crate::catalog::{emote, switchblade};
    let mut state = Session::default();
    // Inert payloads cannot open a real endpoint even if a guard regresses.
    let unit = Unit::new(0x114, b"test", 1);
    let empty = emote::Animation {
        frames: Vec::new(),
        ..Default::default()
    };
    let jobs = [
        Job::Emote(Some(empty)),
        Job::Switchblade(unit, Box::<switchblade::Screens>::default()),
    ];
    state.lighting_revoked.store(true, Ordering::Release);
    for job in jobs {
        let (reply, _, progress) = state.dispatch_editor(job, &|_| unreachable!());
        assert_eq!(progress, Some(WriteEvidence::NotSent));
        assert!(matches!(reply?,
            Reply::Emote(Err(e)) | Reply::Switchblade(_, Err(e))
                if e == scenes::MANAGEMENT_DISABLED));
    }
    let (reply, _, _) = state.dispatch_editor(Job::Emote(None), &|_| unreachable!());
    assert!(matches!(reply?, Reply::Emote(Ok(link)) if link.upgrade().is_none()));
    Ok(())
}

#[test]
fn manual_fire_requires_the_same_unit_and_yields_to_quick_lighting() -> Result<()> {
    use crate::catalog::quick_lighting::matrix::still::fire;
    const PID: u16 = 0x0221;
    let unit = Unit::new(PID, b"legacy keyboard", 4);
    let rows = [(
        Control::Brightness {
            tx: 0xff,
            extended: false,
            zone: 5,
        },
        Value::Brightness(72),
    )];
    let request = || {
        let mut review = fire::Review::new(unit, &rows, 3, 5).unwrap();
        review.approve();
        Request {
            id: RequestId(42),
            job: Job::PlayFire(review, 21),
            arrival: Some(unit),
        }
    };
    let _guard = scenes::install_device_lighting(Default::default());
    let mut state = Session {
        usb: vec![PID],
        arrivals: [(PID, unit)].into(),
        ..Default::default()
    };
    state.reconcile_device_lighting();
    assert!(request().job.writes_lighting());
    assert_eq!(request().job.arrival_pid(), Some(PID));
    for power in [(true, 5), (false, 6)] {
        assert!(
            state
                .preflight(request(), power, &|_, reply| {
                    assert!(matches!(reply, Reply::Scene(Err(_))));
                })
                .is_none()
        );
    }
    state.usb.push(PID);
    assert!(!state.current_request(&request()));
    state.usb.pop();
    state
        .arrivals
        .insert(PID, Unit::new(PID, b"legacy keyboard", 5));
    assert!(!state.current_request(&request()));
    state.arrivals.insert(PID, unit);
    let mut missing = request();
    missing.arrival = None;
    assert!(!state.current_request(&missing));

    struct Matrix([u8; 90], Rc<Cell<usize>>);
    impl Transport for Matrix {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            self.0 = *d;
            self.0[0] = 2;
            match &d[5..] {
                [3, 0, 0x86, ..] => self.0[8] = 1,
                [3, 3, 0x83, 1, 5, ..] => self.0[10] = 72,
                [70, 3, 11, 255, _, 0, 21, ..] | [2, 3, 10, 5, 0, ..] => {
                    self.1.set(self.1.get() + 1)
                }
                _ => panic!("unexpected command {:02X?}", &d[1..13]),
            }
            self.0[88] = self.0[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.0)
        }
    }
    let writes = Rc::new(Cell::new(0));
    let link = Link {
        pid: PID,
        io: Box::new(Matrix([0; 90], writes.clone())),
    };
    let checked = state
        .preflight(request(), (false, 5), &|_, _| panic!())
        .unwrap();
    state.before_lighting_change(&checked.job)?;
    let (reply, _, write) = with_control_links(vec![link], || {
        on_unit(checked.arrival, || {
            state.dispatch_editor(checked.job, &|_| panic!())
        })
    });
    let Reply::Scene(result) = reply? else {
        panic!()
    };
    assert_eq!(result, Ok(()));
    assert_eq!(write, Some(WriteEvidence::Sent));
    assert_eq!(
        state
            .scene_tokens()
            .get(&crate::studio::Output::Product(PID)),
        Some(&21)
    );
    assert_eq!(writes.get(), 7);
    state.panels.tick()?;
    assert_eq!(writes.get(), 14);
    let quick = Plan::build(PID, &rows, None, Some(Value::Effect(1, [29, 30, 31])))?;
    state.before_lighting_change(&Job::QuickLighting(quick))?;
    assert!(state.scene_tokens().is_empty());
    state.panels.tick()?;
    assert_eq!(writes.get(), 14);
    Ok(())
}

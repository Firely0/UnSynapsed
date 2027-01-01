use super::*;

#[test]
fn keyboard_brightness_rechecks_only_the_same_slot_after_one_acknowledged_write() {
    struct Backlight {
        sim: Simulated,
        reads: usize,
        case: &'static str,
    }
    impl crate::link::Transport for Backlight {
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            if !self.sim.writes.borrow().is_empty() && b[7] == 0x84 {
                self.reads += 1;
                match (self.case, self.reads, b[6]) {
                    ("timeout", 1, 5) | ("timeout", 3, 15) | ("offline", _, _) => {
                        bail!("USB timeout")
                    }
                    ("stale", 2 | 5 | 8, 15) => {
                        self.sim.values.insert(key(b), vec![1, 5, 127]);
                    }
                    ("stale", 11, 15) => {
                        self.sim.values.insert(key(b), vec![1, 5, 0]);
                    }
                    ("switch", 3, 5) => {
                        self.sim.values.insert(key(b), vec![2]);
                    }
                    ("external", 2, 15) => {
                        self.sim.values.insert(key(b), vec![1, 5, 64]);
                    }
                    ("switch" | "external", 4.., _) => panic!("must stop after a conflict"),
                    _ => (),
                }
            }
            self.sim.send(b)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.sim.recv()
        }
    }
    let pid = 0x0228;
    let control = Control::Brightness {
        tx: 0x1f,
        extended: true,
        zone: 5,
    };
    let previous = Value::Brightness(127);
    for case in ["timeout", "stale", "switch", "external", "offline"] {
        let mut sim = Simulated::default();
        sim.values.insert((5, 4, 0, 0), vec![1]);
        let writes = sim.writes.clone();
        let io = Box::new(Backlight {
            sim,
            case,
            reads: 0,
        });
        let mut session =
            Session::from_controls(Link { pid, io }, vec![(control, previous)], Some(1));
        let mut evidence = None;
        let result = session.apply_observed(
            Change {
                pid,
                control,
                previous,
                next: Value::Brightness(0),
            },
            &mut evidence,
        );
        assert_eq!(*writes.borrow(), [vec![0x1f, 15, 4, 1, 5, 0]], "{case}");
        assert_eq!(
            result.is_ok(),
            matches!(case, "timeout" | "stale"),
            "{case}: {result:?}"
        );
        assert_eq!(
            evidence,
            match case {
                "external" => Some(WriteEvidence::Different(Value::Brightness(64))),
                "offline" | "switch" => Some(WriteEvidence::Sent),
                _ => None,
            }
        );
    }
}

#[test]
fn fixed_brightness_rolls_back_only_zones_this_gesture_attempted() -> Result<()> {
    struct Zones {
        sim: Simulated,
        external: bool,
        reject: bool,
        second: u8,
    }
    impl crate::link::Transport for Zones {
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            if b[9] == self.second && self.sim.writes.borrow().len() == 1 {
                if self.external && matches!((b[6], b[7]), (3, 0x83) | (15, 0x84)) {
                    // A different app has just selected the same level.
                    // The GET fails our precondition before any second SET.
                    self.sim.values.insert(key(b), vec![b[8], b[9], 65]);
                }
                self.sim.ignore_write = self.reject;
            } else {
                self.sim.ignore_write = false;
            }
            self.sim.send(b)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.sim.recv()
        }
    }
    for &pid in PRODUCTS.keys() {
        let controls = quick_lighting::fixed_brightness_controls(pid);
        if controls.is_empty() || strips::spec(pid).is_some() {
            continue;
        }
        let zone = |c| match c {
            Control::Brightness { zone, .. } => zone,
            _ => unreachable!(),
        };
        let allowed: Vec<_> = controls
            .iter()
            .map(|&c| (c, Value::Brightness(127)))
            .collect();
        let slot = onboard::spec(pid).is_some_and(|s| s.slots > 1).then_some(1);
        for (external, reject) in [(false, false), (true, false), (false, true)] {
            let mut sim = Simulated::default();
            sim.values.insert((5, 4, 0, 0), vec![1]);
            let writes = sim.writes.clone();
            let io = Box::new(Zones {
                sim,
                external,
                reject,
                second: zone(controls[1]),
            });
            let mut session = Session::from_controls(Link { pid, io }, allowed.clone(), slot);
            let plan = quick_lighting::Plan::fixed_brightness(pid, &allowed, 65)?;
            let result = session.apply_quick_lighting(plan);
            assert_eq!(
                result.is_ok(),
                !external && !reject,
                "{pid:04x}: {result:?}"
            );
            let sent = writes
                .borrow()
                .iter()
                .map(|request| (request[4], request[5]))
                .collect::<Vec<_>>();
            let first = zone(controls[0]);
            let expected = if external {
                vec![(first, 65), (first, 127)]
            } else if reject {
                vec![(first, 65), (zone(controls[1]), 65), (first, 127)]
            } else {
                controls.iter().map(|&c| (zone(c), 65)).collect()
            };
            assert_eq!(
                sent, expected,
                "{pid:04x}, external={external}, rejected={reject}"
            );
        }
    }
    Ok(())
}

#[test]
fn keyboard_brightness_targets_the_reviewed_backlight_instead_of_live_zero() -> Result<()> {
    // 0228 can ACK 0F/04 on selector zero and continue to report 100%.
    // The physical backlight and the live effect have separate routes.
    for (pid, tx, chroma) in [
        (0x0228, 0x1f, 0x1f),
        (0x024e, 0x3f, 0x1f),
        (0x0271, 0x9f, 0x9f),
    ] {
        let fixed = Control::Brightness {
            tx,
            extended: true,
            zone: 5,
        };
        let live = Control::Zone {
            tx: chroma,
            zone: 5,
        };
        let active = |slot| {
            onboard::spec(pid)
                .is_some_and(|s| s.slots > 1)
                .then_some(slot)
        };
        let allowed = [
            (fixed, Value::Brightness(127)),
            (live, Value::Brightness(255)),
        ];
        let build = |v| quick_lighting::Plan::build(pid, &allowed, Some(v), None);
        for (slot, level) in [(1, 56), (2, 0), (1, 255)] {
            let mut sim = Simulated::default();
            sim.values.insert((5, 4, 0, 0), vec![slot]);
            sim.values.insert((15, 0, 0, 0), vec![5, 0, 3, 6, 22]);
            sim.values.insert((15, 4, 0, 5), vec![0, 5, 255]);
            let writes = sim.writes.clone();
            let plan = build(level)?;
            assert!(plan.confirmation().contains("keyboard’s active profile"));
            assert!(
                !plan
                    .confirmation()
                    .contains("Onboard profile settings stay unchanged")
            );
            let link = Link {
                pid,
                io: Box::new(sim),
            };
            let mut session = Session::from_controls(link, allowed.to_vec(), active(slot));
            session.apply_quick_lighting(plan)?;
            assert_eq!(
                *writes.borrow(),
                [vec![tx, 15, 4, active(slot).unwrap_or(1), 5, level]]
            );
        }
        assert!(quick_lighting::Plan::build(pid, &allowed[1..], Some(56), None).is_err());
        assert!(
            quick_lighting::Plan::build(pid, &[allowed[0], allowed[0], allowed[1]], Some(56), None)
                .is_err()
        );
        for changed in ["slot", "zones", "level"] {
            let mut sim = Simulated::default();
            sim.values
                .insert((5, 4, 0, 0), vec![if changed == "slot" { 2 } else { 1 }]);
            let mut zones = vec![5, 0, 3, 6, 22];
            if changed == "zones" {
                zones.extend([4, 0, 3, 1, 1]);
            }
            if changed == "level" {
                sim.values.insert((15, 4, 1, 5), vec![1, 5, 67]);
            }
            sim.values.insert((15, 0, 0, 0), zones);
            let writes = sim.writes.clone();
            let link = Link {
                pid,
                io: Box::new(sim),
            };
            let mut session = Session::from_controls(link, allowed.to_vec(), active(1));
            assert!(
                session.apply_quick_lighting(build(56)?).is_err(),
                "{pid:04X}: {changed}"
            );
            assert!(writes.borrow().is_empty());
        }
    }
    Ok(())
}

#[test]
fn trinity_brightness_reads_each_real_region_and_confirms_the_selected_slot() -> Result<()> {
    let mut sim = Simulated::default();
    let writes = sim.writes.clone();
    sim.values.insert(
        (15, 0, 0, 0),
        vec![4, 1, 1, 1, 1, 1, 1, 1, 1, 1, 17, 1, 1, 1, 1, 0],
    );
    // Region zero cannot answer GET, and the other slots have a different level.
    sim.values.insert((15, 4, 2, 0), vec![]);
    for zone in [1, 4, 17] {
        sim.values.insert((15, 4, 2, zone), vec![2, zone, 60]);
    }
    let mut link = Link {
        pid: 0x67,
        io: Box::new(sim),
    };
    let master = Control::Brightness {
        tx: 0x3f,
        extended: true,
        zone: 0,
    };
    assert!(PRODUCTS[&link.pid].controls.contains(&master));
    assert_eq!(master.read_at(&mut link, 2)?, Value::Brightness(60));
    let mut settings = BTreeMap::from([("Brightness".into(), Value::Brightness(20))]);
    let plan = onboard_settings::review(&mut link, 2, &settings)?;
    settings.insert("zone-4".into(), Value::Brightness(90));
    assert!(onboard_settings::review(&mut link, 2, &settings).is_err());
    assert!(writes.borrow().is_empty());
    onboard_settings::store(&mut link, &plan, |_| Ok(()))?;
    assert_eq!(*writes.borrow(), [vec![0x3f, 15, 4, 2, 0, 20]]);
    assert_eq!(master.read_at(&mut link, 2)?, Value::Brightness(20));
    assert_eq!(master.read_at(&mut link, 1)?, Value::Brightness(127));
    Ok(())
}

#[test]
fn trinity_brightness_rejects_missing_extra_duplicate_or_mixed_regions() {
    for zones in [&[1, 4][..], &[1, 4, 17, 3], &[1, 4, 4], &[1, 4, 17]] {
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        sim.values.insert(
            (15, 0, 0, 0),
            zones.iter().flat_map(|&id| [id, 1, 1, 1, 1]).collect(),
        );
        if zones == [1, 4, 17] {
            sim.values.insert((15, 4, 2, 17), vec![2, 17, 60]);
        }
        let mut link = Link {
            pid: 0x67,
            io: Box::new(sim),
        };
        let settings = BTreeMap::from([("Brightness".into(), Value::Brightness(20))]);
        assert!(onboard_settings::review(&mut link, 2, &settings).is_err());
        assert!(writes.borrow().is_empty());
    }
}

#[test]
fn trinity_effect_reads_keep_unknown_palettes_out_of_live_edits() {
    let pid = 0x67;
    let tx = 0x1f;
    for standard in [true, false] {
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        let zones = [1, 4, 17];
        sim.values.insert(
            (15, 0, 0, 0),
            zones.into_iter().flat_map(|id| [id, 1, 1, 1, 1]).collect(),
        );
        for zone in zones {
            // Synthetic counterexample for #17. The dock's startup
            // variant has never been confirmed on the Trinity.
            let report = if standard {
                vec![0, zone, 3, 0, 0, 0]
            } else {
                vec![0, zone, 3, 0, 4, 1, 255, 0, 0]
            };
            sim.values.insert((15, 2, 0, zone), report);
            sim.values.insert((15, 4, 0, zone), vec![0, zone, 255]);
        }
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let rows = read_controls(&PRODUCTS[&pid], &mut link);
        for zone in zones {
            assert!(rows.contains(&(Control::Zone { tx, zone }, Ok(Value::Brightness(255)))));
            let (_, effect) = rows.iter().find(|(c, _)| {
                matches!(*c, Control::Effect { tx: t, zone: z, .. } if t == tx && z == zone)
            }).unwrap();
            if standard {
                assert_eq!(effect, &Ok(Value::Effect(3, [0; 3])));
            } else {
                assert_eq!(
                    effect.as_ref().unwrap_err(),
                    &format!(
                        "Spectrum reported with an unsupported palette (0F/82 slot 0, zone {zone}, ID 3, flags 00, rate 4, colors 1, 9 bytes)"
                    )
                );
            }
        }
        let allowed: Vec<_> = rows
            .into_iter()
            .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
            .collect();
        let next = Value::Effect(1, [1, 2, 3]);
        assert_eq!(
            quick_lighting::Plan::build(pid, &allowed, None, Some(next)).is_ok(),
            standard
        );
        assert!(writes.borrow().is_empty());
    }
}

#[test]
fn basilisk_dock_live_levels_require_all_three_successful_reads() {
    let mut rows = [1, 4, 10]
        .map(|zone| (Control::Zone { tx: 0x1f, zone }, Ok(Value::Brightness(255))))
        .to_vec();
    assert!(basilisk_dock_live_levels(&rows));
    rows[2].1 = Err("Unreadable underglow".into());
    assert!(!basilisk_dock_live_levels(&rows));
    rows.pop();
    assert!(!basilisk_dock_live_levels(&rows));
}

#[test]
fn manual_mat_level_preserves_automatic_mode_and_rejects_foreign_calibrations() -> Result<()> {
    let sim = Simulated::default();
    let log = sim.writes.clone();
    let mut l = Link {
        pid: 0xb9,
        io: Box::new(sim),
    };
    let c = Control::SurfaceTracking;
    let state = Value::SurfaceTracking;
    assert_eq!(c.read(&mut l)?, state(None));
    assert!(c.change(&mut l, state(None), state(Some(11))).is_err());
    c.change(&mut l, state(None), state(Some(4)))?;
    c.change(&mut l, state(Some(4)), state(Some(1)))?;
    c.change(&mut l, state(Some(1)), state(None))?;
    assert_eq!(
        log.borrow().as_slice(),
        &[
            vec![31, 11, 3, 1, 4, 1],
            vec![31, 11, 5, 1, 4, 4, 0, 0, 0, 0, 0, 0, 0],
            vec![31, 11, 5, 1, 4, 1, 0, 0, 0, 0, 0, 0, 0],
            vec![31, 11, 3, 1, 4, 0]
        ]
    );
    for data in [
        vec![0, 4, 1, 0, 0, 0, 0, 0, 0, 0],
        vec![1, 4, 3, 1, 0, 0, 0, 0, 0, 0],
        vec![1, 4, 11, 0, 0, 0, 0, 0, 0, 0],
    ] {
        let mut sim = Simulated::default();
        let log = sim.writes.clone();
        sim.values.insert((11, 5, 0, 0), data);
        let mut l = Link {
            pid: 0xb9,
            io: Box::new(sim),
        };
        assert!(c.change(&mut l, state(None), state(Some(1))).is_err());
        assert!(log.borrow().is_empty());
    }
    Ok(())
}

use super::*;

#[test]
fn unverified_quick_effect_does_not_block_other_profile_settings() -> Result<()> {
    // #17: the device lists live effects but won't confirm a matching
    // stored effect. Exercise each possible header mismatch separately.
    for (report, rejected) in [
        (vec![0, 4, 3, 0, 0, 0], false),
        (vec![2, 1, 3, 0, 0, 0], true), // link rejects the wrong zone
        (vec![2, 4, 31, 0, 0, 0], false),
        (vec![2, 4, 3, 0, 4, 1, 255, 0, 0], false),
        (vec![2, 4, 1, 0, 0, 1], true),
    ] {
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        sim.values.insert(
            (15, 0, 0, 0),
            [1, 4, 17]
                .into_iter()
                .flat_map(|id| [id, 1, 1, 1, 1])
                .collect(),
        );
        sim.values.insert((15, 2, 2, 4), report);
        let mut link = Link {
            pid: 0x67,
            io: Box::new(sim),
        };
        let target = Value::Effect(1, [1, 2, 3]);
        let mut settings = BTreeMap::from([
            ("Brightness".into(), Value::Brightness(20)),
            ("Quick effect".into(), target),
        ]);
        let review = onboard_settings::review(&mut link, 2, &settings);
        assert!(writes.borrow().is_empty());
        if rejected {
            assert!(review.is_err());
            continue;
        }
        let plan = review?;
        assert_eq!(plan.len(), 1);
        assert!(
            matches!(&plan.skipped[..], [note] if note.contains("Quick effect · slot 2") && note.contains("0F/82"))
        );
        settings.insert("effect-4".into(), target);
        assert!(onboard_settings::review(&mut link, 2, &settings).is_err());
        assert!(writes.borrow().is_empty());
        onboard_settings::store(&mut link, &plan, |_| Ok(()))?;
        assert_eq!(*writes.borrow(), [vec![0x3f, 15, 4, 2, 0, 20]]);
    }
    Ok(())
}

#[test]
fn unified_lighting_resolves_only_advertised_decorative_profile_zones() {
    use crate::product::{Preference, Profiles, preference_key};
    let mut profiles = Profiles::default();
    profiles.preferences.insert(
        profiles.selected.clone(),
        BTreeMap::from([
            (
                preference_key("Lighting", "Brightness", "Brightness"),
                Preference::Number(10),
            ),
            (
                preference_key("Lighting", "Effects", "Quick Effect"),
                Preference::Choice("Static".into()),
            ),
            (
                preference_key("Lighting", "Effects", "Color"),
                Preference::Color([1, 2, 3]),
            ),
        ]),
    );
    let edits = BTreeMap::from([
        ("Logo brightness".into(), Value::Brightness(42)),
        ("effect-5".into(), Value::Effect(3, [0; 3])),
    ]);
    let settings = onboard_settings::project(&PRODUCTS[&0xa7], &profiles, edits);
    let mut sim = Simulated::default();
    let writes = sim.writes.clone();
    sim.values.insert(
        (15, 0, 0, 0),
        vec![3, 1, 1, 1, 1, 4, 1, 1, 1, 1, 5, 1, 1, 1, 1],
    );
    for zone in [4, 5] {
        sim.values
            .insert((15, 2, 2, zone), vec![2, zone, 8, 0, 0, 0]);
    }
    let mut link = Link {
        pid: 0xa7,
        io: Box::new(sim),
    };
    let plan = onboard_settings::review(&mut link, 2, &settings).unwrap();
    assert_eq!(plan.len(), 4);
    assert!(writes.borrow().is_empty());
    onboard_settings::store(&mut link, &plan, |_| Ok(())).unwrap();
    let packets = writes.borrow();
    assert_eq!(packets.len(), 4);
    assert!(packets.contains(&vec![0x1f, 15, 4, 2, 4, 42]));
    assert!(packets.contains(&vec![0x1f, 15, 4, 2, 5, 26]));
    assert!(packets.contains(&vec![0x1f, 15, 2, 2, 4, 1, 0, 0, 1, 1, 2, 3]));
    assert!(packets.contains(&vec![0x1f, 15, 2, 2, 5, 3, 0, 0, 0]));
}

#[test]
fn lancehead_te_keeps_slot_zero_echoes_scoped_to_the_reviewed_effect() -> Result<()> {
    let effect = Control::Effect {
        tx: 0x1f,
        zone: 4,
        mask: 0x10b,
    };
    let red = Value::Effect(1, [255, 0, 0]);
    let blue = Value::Effect(1, [0, 0, 255]);
    let settings = BTreeMap::from([("effect-4".into(), blue)]);
    let sim = |previous, ignored| {
        let mut transport = Simulated {
            ignore_write: ignored,
            ..Default::default()
        };
        for (slot, value) in [(1, red), (4, previous)] {
            let mut echo = presets::data(0, 4, value).unwrap();
            echo.resize(12, 0);
            transport.values.insert((15, 2, slot, 4), echo);
        }
        let writes = transport.writes.clone();
        (
            Link {
                pid: 0x0060,
                io: after_reply(transport, |state| {
                    // The SET contains the slot. The following GET, even
                    // after a successful write, clears it and pads to 12.
                    if state.last[6..8] == [15, 2] {
                        let echo = state.values.get_mut(&(15, 2, 4, 4)).unwrap();
                        echo.resize(12, 0);
                        echo[0] = 0;
                    }
                }),
            },
            writes,
        )
    };
    let spectrum = Value::Effect(3, [0; 3]);
    let (mut link, writes) = sim(spectrum, false);
    let plan = onboard_settings::review(&mut link, 4, &settings)?;
    assert_eq!(plan.len(), 1);
    assert!(writes.borrow().is_empty());
    // A newer value or a SET that never took effect must not pass.
    for (previous, ignored, attempts) in [(red, false, 0), (spectrum, true, 1)] {
        let (mut other, sent) = sim(previous, ignored);
        assert!(onboard_settings::store(&mut other, &plan, |_| Ok(())).is_err());
        assert_eq!(sent.borrow().len(), attempts);
    }
    onboard_settings::store(&mut link, &plan, |_| Ok(()))?;
    assert_eq!(
        *writes.borrow(),
        [vec![0x1f, 15, 2, 4, 4, 1, 0, 0, 1, 0, 0, 255]]
    );
    assert_eq!(effect.read_at(&mut link, 1)?, red);
    assert_eq!(effect.read_at(&mut link, 4)?, blue);
    Ok(())
}

#[test]
fn profile_review_refuses_wrong_echo_conflicting_lights_and_stale_guard() {
    let sim = Simulated::default();
    let writes = sim.writes.clone();
    let mut link = Link {
        pid: 0xa7,
        io: Box::new(sim),
    };
    let mut settings = BTreeMap::new();
    assert_eq!(
        onboard_settings::review(&mut link, 2, &settings)
            .unwrap()
            .len(),
        0
    );
    settings.insert("Logo brightness".into(), Value::Brightness(20));
    for slot in [0, 6] {
        assert!(onboard_settings::review(&mut link, slot, &settings).is_err());
    }
    let plan = onboard_settings::review(&mut link, 2, &settings).unwrap();
    let mut guard = 0;
    assert!(
        onboard_settings::store(&mut link, &plan, |_| {
            guard += 1;
            ensure!(guard == 1, "Active slot changed");
            Ok(())
        })
        .is_err()
    );
    settings.insert("zone-4".into(), Value::Brightness(30));
    assert!(onboard_settings::review(&mut link, 2, &settings).is_err());
    settings.remove("zone-4");
    // Link accepts an effect echo with slot zero on some devices.
    // Never use that as confirmation for another profile.
    settings.insert("effect-4".into(), Value::Effect(1, [255, 0, 0]));
    assert!(onboard_settings::review(&mut link, 2, &settings).is_err());
    assert!(writes.borrow().is_empty());
}

#[test]
fn basilisk_x_static_save_requires_a_reviewed_stable_echo_and_never_retries() -> Result<()> {
    use super::quick_lighting::StaticColor;
    use crate::link::Transport;

    struct Mouse(Simulated, bool);
    impl Transport for Mouse {
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            self.0.send(b)?;
            if self.1 && b[6..11] == [15, 2, 1, 1, 1] {
                bail!("Lost wheel acknowledgement")
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.0.recv()
        }
    }
    let pid = 0xb9;
    let color = [1, 2, 3];
    let request = StaticColor {
        pid,
        slot: crate::model::Slot::named(1, "Default"),
        profile: "Local".into(),
        color,
    };
    for scenario in [
        "stored",
        "ack",
        "lost",
        "live",
        "slot",
        "twin",
        "wrong-zone",
        "short",
        "palette",
        "stream",
    ] {
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        let live = Value::Effect(1, color);
        let control = Control::Effect {
            tx: 0x1f,
            zone: 1,
            mask: 0x10b,
        };
        let report = match scenario {
            "stored" => vec![1, 1, 3, 0, 0, 0],
            "short" => vec![0, 1, 3],
            "palette" => vec![0, 1, 1, 0, 0, 1],
            "wrong-zone" => vec![0, 4, 3, 0, 0, 0],
            "stream" => vec![0, 1, 8, 0, 0, 0],
            "ack" => vec![0, 1, 3, 1, 40, 1, 10, 20, 30, 0, 0, 0],
            _ => presets::data(0, 1, live)?,
        };
        sim.values.insert((0, 4, 0, 0), vec![0, 0]);
        sim.values.insert((15, 0, 0, 0), vec![1, 1, 1, 1, 1]);
        sim.values.insert((15, 2, 0, 1), presets::data(0, 1, live)?);
        sim.values.insert((15, 2, 1, 1), report);
        let allowed = vec![
            (Control::Zone { tx: 0x1f, zone: 1 }, Value::Brightness(127)),
            (control, live),
        ];
        let mut session = Session::from_controls(
            Link {
                pid,
                io: Box::new(Mouse(sim, scenario == "lost")),
            },
            allowed,
            None,
        );
        let review = session.review_static_color(request.clone());
        assert!(writes.borrow().is_empty());
        if matches!(scenario, "wrong-zone" | "short" | "palette" | "stream") {
            assert!(review.is_err(), "{scenario}");
            continue;
        }
        let mut plan = review.with_context(|| scenario)?;
        let unverified = scenario != "stored";
        assert_eq!(plan.write_only(), unverified);
        assert_eq!(
            plan.confirmation()
                .contains("cannot read, verify or restore"),
            unverified
        );
        assert!(plan.live_edits().is_empty() && plan.observed_edits().is_empty());
        assert!(plan.matches_preferences(None, Some(live)));
        assert!(!plan.matches_preferences(None, Some(Value::Effect(1, [4; 3]))));
        // No amount of successful probing authorizes the write.
        assert!(session.apply_quick_lighting(plan).is_err());
        assert!(writes.borrow().is_empty());
        plan = session.review_static_color(request.clone())?;
        plan.approve_storage();
        if matches!(scenario, "live" | "slot") {
            let (l, _) = session.0.as_mut().unwrap();
            let selector = u8::from(scenario == "slot");
            l.request(0x1f, 15, 2, 6, &[selector, 1, 3, 0, 0, 0])?;
            writes.borrow_mut().clear();
        }
        let mut evidence = None;
        let run = || session.apply_quick_lighting_observed(plan, &mut evidence);
        let result = if scenario == "twin" {
            units::Scope::Device(units::Unit::new(pid, b"twin", 1)).run(run)
        } else {
            run()
        };
        if matches!(scenario, "twin" | "live" | "slot") {
            assert!(result.is_err() && writes.borrow().is_empty(), "{scenario}");
            assert!(matches!(evidence, Some(WriteEvidence::NotSent)));
            continue;
        }
        if scenario == "lost" {
            assert!(result.is_err() && evidence.is_none());
        } else {
            result?;
            if unverified {
                assert!(matches!(evidence, Some(WriteEvidence::Sent)));
            }
        }
        assert_eq!(
            *writes.borrow(),
            [vec![0x1f, 15, 2, 1, 1, 1, 0, 0, 1, 1, 2, 3]]
        );
    }
    Ok(())
}

#[test]
fn static_color_review_only_changes_restorable_effects_on_the_reviewed_slot() -> Result<()> {
    use super::quick_lighting::StaticColor;
    use crate::link::Transport;

    struct Mouse(Simulated, bool);
    impl Transport for Mouse {
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            if self.1 && b[6..11] == [15, 2, 1, 4, 1] {
                bail!("Second zone rejected the color")
            }
            self.0.send(b)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.0.recv()
        }
    }
    let color = [1, 2, 3];
    for (pid, stored, stale, fail) in [
        (0xaa, vec![1, 4, 3, 0, 0, 0], false, false),
        (0xab, vec![1, 4, 3, 0, 0, 0], false, false),
        (0xcc, vec![1, 4, 3, 0, 0, 0], true, false),
        (0xcd, vec![1, 4, 3, 0, 0, 0], true, false),
        (0xcd, vec![1, 4, 3, 0, 0, 0], false, true),
        (0x67, vec![0, 4, 3, 0, 0, 0], false, false),
        (0xaa, vec![1, 4, 8, 0, 0, 0], false, false),
    ] {
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        sim.values.insert((0, 4, 0, 0), vec![0, 0]);
        sim.values
            .insert((15, 0, 0, 0), vec![1, 1, 1, 1, 1, 4, 1, 1, 1, 1]);
        let mut allowed = vec![];
        for zone in [1, 4] {
            let live = if pid == 0xab {
                Value::Effect(3, [0; 3])
            } else {
                Value::Effect(1, color)
            };
            sim.values
                .insert((15, 2, 0, zone), presets::data(0, zone, live)?);
            sim.values
                .insert((15, 2, 1, zone), vec![1, zone, 3, 0, 0, 0]);
            allowed.push((Control::Zone { tx: 0x1f, zone }, Value::Brightness(127)));
            allowed.push((
                Control::Effect {
                    tx: 0x1f,
                    zone,
                    mask: 0x10b,
                },
                live,
            ));
        }
        let unsupported = stored[0] != 1 || stored[2] == 8;
        sim.values.insert((15, 2, 1, 4), stored);
        let mut session = Session::from_controls(
            Link {
                pid,
                io: Box::new(Mouse(sim, fail)),
            },
            allowed,
            Some(1),
        );
        let request = StaticColor {
            pid,
            slot: crate::model::Slot::named(1, "Default"),
            profile: "Local".into(),
            color,
        };
        let review = session.review_static_color(request.clone());
        assert!(writes.borrow().is_empty());
        if unsupported {
            assert!(review.is_err());
            continue;
        }
        let mut plan = review?;
        assert_eq!(plan.storage(), Some(&request));
        assert!(plan.confirmation().contains("onboard slot 1"));
        if pid == 0xaa {
            assert!(session.apply_quick_lighting(plan).is_err());
            assert!(writes.borrow().is_empty());
            plan = session.review_static_color(request)?;
        }
        plan.approve_storage();
        if stale && pid == 0xcd {
            let twin = units::Scope::Device(units::Unit::new(pid, b"twin", 1));
            let result = twin.run(|| session.apply_quick_lighting(plan));
            assert!(result.is_err() && writes.borrow().is_empty());
            continue;
        }
        if stale {
            let (l, _) = session.0.as_mut().unwrap();
            l.request(0x1f, 15, 2, 6, &[1, 4, 0, 0, 0, 0])?;
            writes.borrow_mut().clear();
        }
        let result = session.apply_quick_lighting(plan);
        let sent = writes.borrow();
        if stale {
            assert!(result.is_err() && sent.is_empty());
        } else {
            assert_eq!(sent[0], [0x1f, 15, 2, 1, 1, 1, 0, 0, 1, 1, 2, 3]);
            assert_eq!(sent.len(), 2);
            if fail {
                assert!(result.is_err());
                assert_eq!(sent[1], [0x1f, 15, 2, 1, 1, 3, 0, 0, 0]);
            } else {
                result?;
                assert_eq!(sent[1], [0x1f, 15, 2, 1, 4, 1, 0, 0, 1, 1, 2, 3]);
            }
        }
    }
    Ok(())
}

#[test]
fn fixed_led_effects_reuse_edition_colors_and_write_only_live_zones() {
    use quick_lighting::Plan;
    // Fixed endpoints per Synapse's non-Chroma mouse definitions and
    // OpenRazer's extended logo/scroll breathing reports (#31).
    for pid in [0x6e, 0x71, 0x98] {
        assert!(!scenes::candidate(pid));
        let mut sim = Simulated::default();
        for (zone, rgb) in [(4, [250, 211, 228]), (1, [255; 3])] {
            let mut data = vec![0, zone, 1, 0, 0, 1];
            data.extend(rgb);
            sim.values.insert((15, 2, 0, zone), data);
        }
        let writes = sim.writes.clone();
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let allowed: Vec<_> = read_controls(&PRODUCTS[&pid], &mut link)
            .into_iter()
            .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
            .collect();
        assert!(Plan::fixed(pid, &[], "Static").is_err());
        let mut custom = allowed.clone();
        for (c, value) in &mut custom {
            if matches!(c, Control::Effect { zone: 4, .. }) {
                *value = Value::Effect(8, [0; 3]);
            }
        }
        assert!(Plan::fixed(pid, &custom, "Breathing").is_err());
        assert!(Plan::fixed(pid, &allowed, "Spectrum Cycling").is_err());
        assert!(Plan::fixed(0xa7, &allowed, "Static").is_err());
        assert!(Plan::fixed(pid, &[allowed.as_slice(), &allowed].concat(), "Static").is_err());
        let plan = Plan::fixed(pid, &allowed, "Breathing").unwrap();
        let first = plan.live_edits()[0];
        assert!(
            first
                .control
                .write_at(&mut link, 1, first.previous, first.next)
                .is_err()
        );
        assert!(
            first
                .control
                .write_at(&mut link, 0, first.previous, Value::Effect(2, [0; 3]))
                .is_err()
        );
        let mut session = Session::from_controls(link, allowed, None);
        session.apply_quick_lighting(plan).unwrap();
        let mut expected = vec![vec![0x3f, 15, 2, 0, 4, 2, 1, 0, 1, 250, 211, 228]];
        if pid != 0x98 {
            expected.push(vec![0x3f, 15, 2, 0, 1, 2, 1, 0, 1, 255, 255, 255]);
        }
        assert_eq!(*writes.borrow(), expected);
    }
}

#[test]
fn fixed_led_edits_require_both_previous_effects_and_recheck_their_color() {
    use quick_lighting::Plan;
    let pid = 0x71;
    for stale in [false, true] {
        let mut sim = Simulated::default();
        sim.values
            .insert((15, 2, 0, 4), vec![0, 4, 2, 1, 0, 1, 255, 255, 255]);
        sim.values.insert(
            (15, 2, 0, 1),
            vec![0, if stale { 1 } else { 4 }, 2, 1, 0, 1, 255, 255, 255],
        );
        let writes = sim.writes.clone();
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let mut allowed: Vec<_> = read_controls(&PRODUCTS[&pid], &mut link)
            .into_iter()
            .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
            .collect();
        if stale {
            for (c, v) in &mut allowed {
                if matches!(c, Control::Effect { zone: 1, .. }) {
                    *v = Value::Effect(2, [1; 3]);
                }
            }
            let plan = Plan::fixed(pid, &allowed, "Static").unwrap();
            let mut session = Session::from_controls(link, allowed, None);
            assert!(session.apply_quick_lighting(plan).is_err());
        } else {
            assert!(Plan::fixed(pid, &allowed, "Static").is_err());
        }
        assert!(writes.borrow().is_empty());
    }
}

#[test]
fn quick_lighting_preflights_both_zones_and_writes_live_profile_only() {
    for stale in [true, false] {
        let mut sim = Simulated::default();
        for zone in [4u8, 5] {
            sim.values
                .insert((15, 2, 0, zone), vec![0, zone, 8, 0, 0, 0]);
            sim.values.insert((15, 4, 0, zone), vec![0, zone, 2]);
        }
        let writes = sim.writes.clone();
        let mut link = Link {
            pid: 0xa7,
            io: Box::new(sim),
        };
        let mut allowed: Vec<_> = read_controls(&PRODUCTS[&0xa7], &mut link)
            .into_iter()
            .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
            .collect();
        if stale {
            let (_, v) = allowed
                .iter_mut()
                .find(|(c, _)| matches!(c, Control::Zone { zone: 5, .. }))
                .unwrap();
            *v = Value::Brightness(4);
        }
        let plan = quick_lighting::Plan::build(
            0xa7,
            &allowed,
            Some(23),
            Some(Value::Effect(1, [1, 2, 3])),
        )
        .unwrap();
        let mut session = Session::from_controls(link, allowed, Some(1));
        let mut write = None;
        let result = session.apply_quick_lighting_observed(plan, &mut write);
        if stale {
            assert!(result.unwrap_err().is::<quick_lighting::StaleLighting>());
            assert_eq!(write, Some(WriteEvidence::NotSent));
        } else {
            result.unwrap();
        }
        let rows = writes.borrow();
        assert_eq!(rows.len(), if stale { 0 } else { 4 });
        assert!(rows.iter().all(|packet| packet[0] == 0x1f
            && packet[1] == 15
            && packet[3] == 0
            && matches!(packet[4], 4 | 5)));
    }
}

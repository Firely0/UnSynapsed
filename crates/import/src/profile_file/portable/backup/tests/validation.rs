//! Cross-check the export allowlist and restore decisions using only synthetic data.
use super::*;

#[test]
fn receiver_wide_controls_stay_out_of_saved_profile_options() -> Result<()> {
    for (group, label, value) in [
        ("Seamless Auto-Pairing", "Enabled", Preference::Toggle(true)),
        (
            "Battery Health Optimizer",
            "Charge Limit",
            Preference::Number(75),
        ),
    ] {
        check_omission(0xcf, preference_key("Customize", group, label), value)?;
    }
    Ok(())
}

#[test]
fn browser_detection_stays_private_for_every_tab_spelling() -> Result<()> {
    for tab in ["Scrolling", "scrolling", "SCROLLING"] {
        check_omission(
            NAGA_V2,
            preference_key(tab, "Scroll Options", "Browser Detection"),
            Preference::Toggle(true),
        )?;
    }
    Ok(())
}

fn check_omission(model: u16, key: String, value: Preference) -> Result<()> {
    let mut source = Library::default();
    let set = source.products.entry(model).or_default();
    set.preferences
        .entry("Default".into())
        .or_default()
        .insert(key.clone(), value.clone());
    source.validate(default_route().model)?;
    let export = prepare_cancellable(snapshot(&source), BTreeMap::new(), BTreeMap::new(), || {
        false
    })?;
    assert_eq!(export.report.included.profiles, 1);
    assert_eq!(export.report.omitted.settings, 1, "{key:?}");
    let mut bundle = archive::decode(&export.bytes)?;
    let Item::Controls(c) = &mut bundle.profiles[0].1 else {
        unreachable!()
    };
    assert!(!c.preferences.contains_key(&key));
    // A matching checksum cannot turn a receiver setting or a private
    // opt-in into a transferable profile option.
    c.preferences.insert(key, value);
    let bytes = archive::encode(&bundle)?;
    assert!(
        archive::decode(&bytes)
            .and_then(|b| b.stage(&Names::default()))
            .is_err()
    );
    Ok(())
}

#[test]
fn spatial_choices_keep_the_saved_off_state_and_only_valid_angles() -> Result<()> {
    use crate::catalog::levels::surround::spatial;
    let mut source = Library::default();
    let mut adjustable = None;
    for p in PRODUCTS
        .values()
        .filter(|p| p.model == p.pid && spatial::supported(p.pid))
    {
        let set = source.products.entry(p.model).or_default();
        let prefs = set.preferences.entry("Default".into()).or_default();
        prefs.insert(spatial::field("Enabled"), Preference::Toggle(false));
        if spatial::height(p.pid) {
            adjustable = Some(p.pid);
            for point in spatial::POINTS {
                prefs.insert(
                    spatial::field(point.code),
                    Preference::Number(point.min.into()),
                );
            }
        }
    }
    let export = prepare(source.clone(), BTreeMap::new(), BTreeMap::new())?;
    assert_eq!(export.report.omitted, Omissions::default());
    assert_eq!(
        archive::decode(&export.bytes)?
            .stage(&Names::default())?
            .library,
        source
    );
    let pid = adjustable.expect("adjustable spatial model");
    check_omission(pid, spatial::field("A2"), Preference::Number(16))?;
    check_omission(
        pid,
        spatial::field("Output"),
        Preference::Choice("private".into()),
    )?;
    check_omission(
        KEYBOARD,
        spatial::field("Enabled"),
        Preference::Toggle(true),
    )
}

#[test]
fn a_profile_missing_its_macro_does_not_displace_a_valid_keymap() -> Result<()> {
    use crate::product::keymaps;
    let mut bundle = archive::decode(&example()?.bytes)?;
    let model = 0x022b;
    let mut set = Profiles::default();
    set.entries.insert("Other".into(), Layers::default());
    set.entries.get_mut("Other").unwrap()[0].insert(
        "KEY_1".into(),
        Assignment {
            binding: local_macro(),
            name: Some("Absent".into()),
        },
    );
    for name in ["Default", "Other"] {
        let mut c = Controls::from(&set, name);
        c.preferences.insert(
            keymaps::FIELD.into(),
            Preference::Keymap(keymaps::Member {
                bank: "Keys".into(),
                id: 1,
            }),
        );
        bundle.profiles.push((model, Item::Controls(Box::new(c))));
        bundle.manifest.counts.profiles += 1;
    }
    let trial = archive::decode(&archive::encode(&bundle)?)?.stage(&Names::default())?;
    assert!(
        trial
            .report
            .rows
            .iter()
            .any(|r| r.name == "Other" && r.status == Status::Missing("Absent".into()))
    );
    let restored = &trial.library.products[&model];
    assert_eq!(restored.entries.len(), 1);
    assert_eq!(
        keymaps::members(restored, "Keys")?,
        [(1, "Default".into())].into()
    );
    assert!(trial.report.conflicting_keymaps.is_empty());
    assert_eq!(trial.report.omitted.settings, 0);
    Ok(())
}

#[test]
fn a_duplicate_scene_cannot_hide_an_invalid_studio_timeline() -> Result<()> {
    let mut bundle = archive::decode(&example()?.bytes)?;
    bundle.scenes.insert("Sun".into(), Light::default());
    bundle.studio = Some(exchange::Backup::new(
        [("Sun".into(), Timeline::default())].into(),
    )?);
    bundle.manifest.counts.scenes = 2;
    let trial = archive::decode(&archive::encode(&bundle)?)?.stage(&Names::default())?;
    assert_eq!(trial.report.omitted.entries.scenes, 2);
    assert_eq!(
        trial
            .report
            .rows
            .iter()
            .filter(|r| r.status == Status::Duplicate)
            .count(),
        2
    );

    // The Studio constructor rejects an invalid timeline. Alter the wire
    // length while keeping every other field and its original order.
    let data = serde_json::to_string(&bundle)?;
    let length = format!(r#""length":{}"#, Timeline::default().length);
    let broken = data.replacen(&length, r#""length":0"#, 1);
    assert_ne!(data, broken);
    let raw = serde_json::value::RawValue::from_string(broken)?;
    let bytes = archive::encode(&raw)?;
    assert!(
        archive::decode(&bytes)
            .and_then(|b| b.stage(&Names::default()))
            .is_err()
    );
    Ok(())
}

#[test]
fn a_partial_restore_cannot_redirect_a_relative_keymap_switch() -> Result<()> {
    use crate::{
        bindings::keymaps::Action,
        product::keymaps::{self, Member},
    };
    // Alphabetical row order differs from numeric switch order.
    for pid in [
        0x0111, 0x0113, 0x0201, 0x0207, 0x0208, 0x022b, 0x0244, 0x02eb,
    ] {
        let keys = if keymaps::desktop(pid) {
            ["KEY_Q", "KEY_W", "KEY_E", "KEY_A"]
        } else if pid == 0x02eb {
            [
                "KEY_UP_DPAD",
                "KEY_DOWN_DPAD",
                "KEY_LEFT_DPAD",
                "KEY_RIGHT_DPAD",
            ]
        } else {
            ["KEY_1", "KEY_2", "KEY_3", "KEY_4"]
        };
        let mut library = Library::default();
        let set = library.products.entry(pid).or_default();
        for (id, name) in [(1, "Default"), (4, "Middle"), (8, "End")] {
            set.entries.entry(name.into()).or_default();
            keymaps::attach(
                set,
                name,
                Some(Member {
                    id,
                    bank: "Keys".into(),
                }),
            )?;
        }
        let actions = [
            (
                "Default",
                [
                    Action::Next,
                    Action::CycleDown,
                    Action::Hold(8),
                    Action::Select(4),
                ],
            ),
            (
                "End",
                [
                    Action::Previous,
                    Action::CycleUp,
                    Action::Hold(1),
                    Action::Select(4),
                ],
            ),
        ];
        for (name, commands) in actions {
            let row = &mut set.entries.get_mut(name).unwrap()[0];
            for (key, action) in keys.into_iter().zip(commands) {
                row.insert(
                    key.into(),
                    Assignment {
                        binding: action.binding(),
                        name: None,
                    },
                );
            }
        }
        let check = |lib: &Library| {
            let set = &lib.products[&pid];
            for (name, commands) in actions {
                let row = &set.entries[name][0];
                assert_eq!(row.len(), 2, "{pid:04x} {name} {row:?}");
                // The wraparound and fixed hold targets have not changed.
                for index in [1, 2] {
                    assert_eq!(row[keys[index]].binding, commands[index].binding());
                }
            }
        };
        let full = prepare(library.clone(), BTreeMap::new(), BTreeMap::new())?;
        assert_eq!(full.report.omitted, Omissions::default(), "{pid:04x}");
        let mut bundle = archive::decode(&full.bytes)?;
        let missing = bundle
            .profiles
            .iter_mut()
            .find(|(_, item)| item.name() == "Middle")
            .unwrap();
        let Item::Controls(c) = &mut missing.1 else {
            unreachable!()
        };
        c.buttons[0].insert(
            keys[0].into(),
            Assignment {
                binding: local_macro(),
                name: Some("Missing".into()),
            },
        );
        let restored = archive::decode(&archive::encode(&bundle)?)?.stage(&Names::default())?;
        assert_eq!(restored.report.omitted.assignments, 4, "{pid:04x}");
        assert!(
            !restored.library.products[&pid]
                .entries
                .contains_key("Middle")
        );
        check(&restored.library);

        // A conflict during export must not change the remaining routes
        // before the archive's manifest and omissions are written.
        let set = library.products.get_mut(&pid).unwrap();
        set.entries.insert("Conflict".into(), Layers::default());
        set.preferences
            .insert("Conflict".into(), set.preferences["Middle"].clone());
        let partial = prepare(library, BTreeMap::new(), BTreeMap::new())?;
        assert_eq!(partial.report.conflicting_keymaps, [4].into());
        assert_eq!(partial.report.omitted.assignments, 4);
        let restored = archive::decode(&partial.bytes)?.stage(&Names::default())?;
        check(&restored.library);
    }
    Ok(())
}

#[test]
fn local_switches_require_a_surviving_target_in_the_same_keypad_bank() -> Result<()> {
    use crate::{
        bindings::keymaps::Action,
        product::keymaps::{self, Member},
    };
    let switch = |action: Action| Assignment {
        binding: action.binding(),
        name: None,
    };
    for pid in [0x0111, 0x0113, 0x0201, 0x0207, 0x0208, 0x022b, 0x0244] {
        let [hold, step, back, invalid] = if keymaps::desktop(pid) {
            ["KEY_Q", "KEY_W", "KEY_E", "KEY_R"]
        } else {
            ["KEY_1", "ScrollUp", "KEY_2", "KEY_3"]
        };
        let mut source = Library::default();
        let set = source.products.entry(pid).or_default();
        for (id, name) in [(1, "Default"), (4, "Other")] {
            set.entries.entry(name.into()).or_default();
            keymaps::attach(
                set,
                name,
                Some(Member {
                    bank: "Keys".into(),
                    id,
                }),
            )?;
        }
        let layers = set.entries.get_mut("Default").unwrap();
        layers[0].insert(hold.into(), switch(Action::Hold(4)));
        layers[0].insert(step.into(), switch(Action::Next));
        set.entries.get_mut("Other").unwrap()[0].insert(back.into(), switch(Action::Select(1)));
        source.validate(default_route().model)?;
        let export = prepare(source.clone(), BTreeMap::new(), BTreeMap::new())?;
        let mut bundle = archive::decode(&export.bytes)?;
        // Keep the ordinary profile importer’s hardware encoding check.
        assert!(bundle.profiles[0].1.check(pid).is_err());
        let staged = archive::decode(&export.bytes)?.stage(&Names::default())?;
        assert_eq!(staged.library, source);
        assert_eq!(staged.report.omitted, Omissions::default());

        let Item::Controls(other) = &mut bundle.profiles[1].1 else {
            unreachable!()
        };
        other.preferences.insert(
            keymaps::FIELD.into(),
            Preference::Keymap(Member {
                bank: "Outside".into(),
                id: 4,
            }),
        );
        let local = Names::new(&source, &BTreeMap::new(), &BTreeMap::new());
        let trial = archive::decode(&archive::encode(&bundle)?)?.stage(&local)?;
        assert_eq!(trial.report.omitted.assignments, 3);
        assert_eq!(trial.library.products[&pid].assignments().count(), 0);

        let mut conflict = archive::decode(&export.bytes)?;
        let Item::Controls(other) = &mut conflict.profiles[1].1 else {
            unreachable!()
        };
        let Some(Preference::Keymap(member)) = other.preferences.get_mut(keymaps::FIELD) else {
            unreachable!()
        };
        member.id = 1;
        let trial = conflict.stage(&local)?;
        assert_eq!(trial.report.conflicting_keymaps, [1].into());
        assert_eq!(trial.report.omitted.assignments, 3);
        assert_eq!(trial.library.products[&pid].assignments().count(), 0);

        let layers = source
            .products
            .get_mut(&pid)
            .unwrap()
            .entries
            .get_mut("Default")
            .unwrap();
        layers[1].insert(hold.into(), switch(Action::Next));
        layers[0].insert("ScrollDown".into(), switch(Action::Hold(4)));
        layers[0].insert(invalid.into(), switch(Action::Select(2)));
        let export = prepare(source, BTreeMap::new(), BTreeMap::new())?;
        assert_eq!(export.report.omitted.assignments, 3);
        assert_eq!(
            archive::decode(&export.bytes)?
                .stage(&Names::default())?
                .library,
            staged.library
        );
    }
    Ok(())
}

//! All inputs are synthetic. Restore into memory, never the user's workspace.
use super::*;
use crate::{
    bindings::{ActionKind, Binding},
    catalog::{levels::outputs, turn},
    model::{NAGA_V2, Slot},
    product::{Assignment, Preference, preference_key},
};
use unsynapsed_engine::studio::Output;

mod matrix;
mod merge;
mod validation;

const KEYBOARD: u16 = 0x258;
const RECEIVER: u16 = 0x271;

fn local_macro() -> Binding {
    Binding {
        kind: ActionKind::MacroRepeat,
        value: 0,
        count: 2,
        mods: 0,
    }
}

fn sample() -> Result<Library> {
    let mut lib = Library {
        profiles: vec![
            Profile {
                name: "Desk".into(),
                maps: [(2, local_macro()), (3, Binding::default())].into(),
                macro_names: [(2, "Play".into())].into(),
                wired_rates: Some([500, 1000]),
                ..Default::default()
            },
            Profile {
                target: Target::Dock,
                name: "Desk".into(),
                lights: [(
                    crate::model::DOCK_ZONE,
                    Light {
                        level: 22,
                        ..Default::default()
                    },
                )]
                .into(),
                ..Default::default()
            },
        ],
        macros: vec![
            Sequence {
                name: "Tap".into(),
                steps: vec![Step::Down(4), Step::Delay(33), Step::Up(4)],
            },
            Sequence {
                name: "Play".into(),
                steps: vec![Step::LoopStart(2), Step::Macro("Tap".into()), Step::LoopEnd],
            },
            Sequence {
                name: "Unassigned".into(),
                steps: vec![Step::RandomDelay(5, 12), Step::Wheel(true)],
            },
        ],
        ..Default::default()
    };
    let folder = lib.folders.add(&[], "Sequences")?;
    lib.folders.place("Play", &folder)?;
    lib.folders.created.insert("Tap".into(), 20);
    lib.folders.set_delay_mode("Tap", 2);
    let set = lib.products.entry(KEYBOARD).or_default();
    let layers = set.entries.get_mut("Default").unwrap();
    layers[0].insert("KEY_2".into(), Assignment::default());
    layers[1].insert(
        "KEY_2".into(),
        Assignment {
            binding: local_macro(),
            name: Some("Play".into()),
        },
    );
    let settings = set.settings.entry("Default".into()).or_default();
    for (id, level) in [(KEYBOARD, 56), (RECEIVER, 220)] {
        settings
            .entry(id)
            .or_default()
            .insert("zone-31".into(), Value::Brightness(level));
    }
    let prefs = set.preferences.entry("Default".into()).or_default();
    prefs.insert(
        preference_key("Lighting", "Brightness", "Brightness"),
        Preference::Number(22),
    );
    prefs.insert(
        preference_key("Lighting", "Effects", "Quick Effect"),
        Preference::Choice("Static".into()),
    );
    prefs.insert(
        preference_key("Lighting", "Effects", "Color"),
        Preference::Color([4, 17, 155]),
    );
    let set = lib.products.entry(NAGA_V2).or_default();
    set.stage_options
        .entry("Default".into())
        .or_default()
        .insert(
            NAGA_V2,
            StageOptions {
                disabled: vec![[800; 2]],
                active: 0,
                split: vec![true],
                ..Default::default()
            },
        );
    set.settings
        .entry("Default".into())
        .or_default()
        .entry(NAGA_V2)
        .or_default()
        .insert(
            "DPI stages".into(),
            Value::Stages {
                count: 1,
                active: 1,
                dpi: [[500; 2]; 5],
            },
        );
    lib.validate(default_route().model)?;
    Ok(lib)
}

fn example() -> Result<Export> {
    prepare(sample()?, BTreeMap::new(), BTreeMap::new())
}

#[test]
fn dual_steps_round_trip_in_the_portable_archive_without_enabling_playback() -> Result<()> {
    use crate::game_keys::{
        depth::{
            Action, Mappings,
            stages::{Output as Button, Pair},
        },
        pad::{Control, Destination},
    };
    let mut source = Library::default();
    for id in [0x244, 0x266, 0x2cf, 0x2eb] {
        let mut pair = Pair::new(id, 27);
        pair.stages[1].output = Button::Button(Destination::Controller(Control::Y));
        if id == 0x2cf {
            pair.stages[0].press = 19659;
            pair.stages[0].release = 256;
        }
        let p = &PRODUCTS[&id];
        let mut rules = Mappings::default();
        let key = p
            .layout()
            .buttons
            .iter()
            .find(|b| pair.available(p, b))
            .unwrap();
        rules.0.insert(key.id.clone(), Action::Stages(pair));
        rules.validate(p)?;
        let set = source.products.entry(id).or_default();
        rules.save(set.preferences.entry(set.selected.clone()).or_default());
    }
    let export = prepare(source.clone(), BTreeMap::new(), BTreeMap::new())?;
    assert_eq!(export.report.omitted, Omissions::default());
    let restored = archive::decode(&export.bytes)?
        .stage(&Names::default())?
        .library;
    assert_eq!(source.products, restored.products);
    Ok(())
}

#[test]
fn local_saves_round_trip_offline_and_name_collisions_never_change_the_destination() -> Result<()> {
    let source = sample()?;
    let mut timeline = Timeline::default();
    timeline
        .positions
        .insert(Output::Product(KEYBOARD), [0, 10]);
    timeline
        .extents
        .insert(Output::Product(KEYBOARD), [320, 80]);
    timeline.layers[0].target = Some(Output::Product(KEYBOARD));
    timeline.layers[0].stops.insert(200, [110, 55, 0]);
    let studio = BTreeMap::from([("../Sun".into(), timeline)]);
    let scenes = BTreeMap::from([(
        "Save".into(),
        Light {
            level: 81,
            ..Default::default()
        },
    )]);
    let export = prepare(source.clone(), scenes.clone(), studio.clone())?;
    assert_eq!(
        export.report.included,
        Counts {
            profiles: 4,
            macros: 3,
            scenes: 2
        }
    );
    assert_eq!(export.report.omitted, Omissions::default());
    let bytes = &export.bytes;
    let trial = archive::decode(bytes)?.stage(&Names::default())?;
    assert_eq!(trial.library, source);
    assert_eq!(trial.scenes, scenes);
    assert_eq!(trial.studio, studio);
    let mut other = source.clone();
    other.macros[0].steps = vec![Step::Down(9), Step::Up(9)];
    let baseline = other.clone();
    let names = Names::new(&other, &scenes, &studio);
    let trial = archive::decode(bytes)?.stage(&names)?;
    assert_eq!(trial.library, source);
    assert!(
        trial
            .report
            .rows
            .iter()
            .all(|r| r.status == Status::NameTaken)
    );
    let dir = tempfile::tempdir()?;
    let first = export.write(dir.path())?;
    let second = export.write(dir.path())?;
    assert_ne!(first, second);
    assert_eq!(first.parent(), Some(dir.path()));
    assert_eq!(fs::read(&first)?, *bytes);
    assert_eq!(fs::read(&second)?, *bytes);
    let checked = preview(&first, &names)?;
    assert_eq!(checked.included, export.report.included);
    assert_eq!(checked.rows.len(), 9);
    assert!(checked.rows.iter().all(|r| r.status == Status::NameTaken));
    assert_eq!(other, baseline);
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    Ok(())
}

#[test]
fn dedicated_and_catalog_slot_samples_preserve_both_layers_and_settings() -> Result<()> {
    let (mouse, _) = unsynapsed_engine::device::simulated_mouse(3, false).export_onboard(3)?;
    let stage = |source: Library| -> Result<Library> {
        let export = prepare(source, BTreeMap::new(), BTreeMap::new())?;
        assert_eq!(export.report.omitted, Omissions::default());
        Ok(archive::decode(&export.bytes)?
            .stage(&Names::default())?
            .library)
    };
    let restored = stage(mouse.clone())?;
    assert_eq!(restored.profiles, mouse.profiles);
    assert_eq!(restored.macros, mouse.macros);
    assert_eq!(restored.profiles[0].maps.len(), 2);
    for pid in [0xa7, 0xa4c, 0xa74, 0xa79] {
        let sample = crate::catalog::onboard::exported_sample(pid)?;
        let restored = stage(sample.clone())?;
        let model = PRODUCTS[&pid].model;
        assert_eq!(restored.macros, sample.macros);
        assert_eq!(
            restored.products[&model].entries,
            sample.products[&model].entries
        );
        assert_eq!(
            restored.products[&model].settings,
            sample.products[&model].settings
        );
        assert!(restored.products[&model].onboard.is_empty());
    }
    Ok(())
}

#[test]
fn desktop_name_conflicts_keep_dedicated_and_bluetooth_profiles_separate() -> Result<()> {
    let mut src = sample()?;
    src.profiles[0].name = "Default".into();
    src.products.insert(WIRED, Profiles::default());
    let existing = Library {
        profiles: vec![
            Profile {
                name: "DEFAULT".into(),
                ..Default::default()
            },
            Profile {
                name: "default".into(),
                target: Target::V2,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let names = Names::new(&existing, &BTreeMap::new(), &BTreeMap::new());
    let export = prepare(src.clone(), BTreeMap::new(), BTreeMap::new())?;
    let trial = archive::decode(&export.bytes)?.stage(&names)?;
    assert_eq!(trial.library, src);
    for (id, expected) in [
        (WIRED, Status::NameTaken),
        (NAGA_V2, Status::NameTaken),
        (0x00e9, Status::Included),
    ] {
        let row = trial
            .report
            .rows
            .iter()
            .find(|row| row.kind == Kind::Profile(id))
            .unwrap();
        assert_eq!(row.status, expected, "{id:04X}");
    }
    Ok(())
}

#[test]
fn unknown_connections_cannot_hide_supported_profiles_or_their_known_settings() -> Result<()> {
    let source = sample()?;
    let export = prepare(source.clone(), BTreeMap::new(), BTreeMap::new())?;
    for with_complete in [false, true] {
        let mut b = archive::decode(&export.bytes)?;
        let index = b
            .profiles
            .iter()
            .position(|(id, _)| *id == KEYBOARD)
            .unwrap();
        if with_complete {
            b.profiles.push(b.profiles[index].clone());
            b.manifest.counts.profiles += 1;
        }
        let Item::Controls(c) = &mut b.profiles[index].1 else {
            unreachable!()
        };
        c.settings.insert(
            0xfff0,
            [("Brightness".into(), Value::Brightness(73))].into(),
        );
        let trial = archive::decode(&archive::encode(&b)?)?.stage(&Names::default())?;
        assert_eq!(trial.library, source);
        if with_complete {
            assert!(
                trial
                    .report
                    .rows
                    .iter()
                    .any(|row| row.status == Status::Unsupported(0xfff0))
            );
            assert_eq!(trial.report.omitted.entries.profiles, 1);
            assert_eq!(trial.report.omitted.settings, 0);
        } else {
            assert!(trial.report.unknown_routes.contains(&0xfff0));
            assert_eq!(trial.report.omitted.entries.profiles, 0);
            assert_eq!(trial.report.omitted.settings, 1);
        }
    }
    Ok(())
}

#[test]
fn conflicts_omit_only_keymap_membership_and_count_whole_profile_skips_once() -> Result<()> {
    use crate::product::keymaps;
    let mut src = sample()?;
    src.profiles[0].games = "local".into();
    src.profiles[0].maps.insert(
        4,
        Binding {
            value: 1,
            ..local_macro()
        },
    );
    src.profiles.push(src.profiles[0].clone());
    let set = src.products.entry(0x022b).or_default();
    set.entries.insert("Other".into(), Layers::default());
    for name in set.entries.keys() {
        set.preferences.entry(name.clone()).or_default().insert(
            keymaps::FIELD.into(),
            Preference::Keymap(keymaps::Member {
                bank: "Keys".into(),
                id: 2,
            }),
        );
    }
    assert!(keymaps::members(set, "Keys").is_err());
    let export = prepare(src, BTreeMap::new(), BTreeMap::new())?;
    assert_eq!(export.report.conflicting_keymaps, [2].into());
    assert_eq!(export.report.omitted.settings, 2);
    assert_eq!(export.report.omitted.assignments, 0);
    assert_eq!(export.report.omitted.entries.profiles, 2);
    let trial = archive::decode(&export.bytes)?.stage(&Names::default())?;
    let restored = &trial.library.products[&0x022b];
    assert_eq!(restored.entries.len(), 2);
    assert!(keymaps::members(restored, "Keys")?.is_empty());
    Ok(())
}

#[test]
fn retain_inert_mappings_but_never_the_approval_that_arms_one() -> Result<()> {
    let mut library = sample()?;
    let pid = 235;
    let model = PRODUCTS[&pid].model;
    let set = library.products.entry(model).or_default();
    set.entries.get_mut("Default").unwrap()[0].insert(
        "Button4".into(),
        Assignment {
            binding: Binding {
                mods: 1,
                ..Binding::new(ActionKind::Perfect180)
            },
            name: None,
        },
    );
    turn::Game::save(
        set,
        "Button4",
        false,
        Some(turn::Game {
            approved_for: Some(pid),
            ..Default::default()
        }),
    );
    assert_eq!(turn::Rule::saved(pid, set).len(), 1);
    library.profiles[0]
        .maps
        .insert(3, Binding::new(ActionKind::SavedSetting));
    let set = library.products.get_mut(&KEYBOARD).unwrap();
    let layers = set.entries.get_mut("Default").unwrap();
    layers[1].get_mut("KEY_2").unwrap().binding = Binding::new(ActionKind::MacroQueue);
    let export = prepare(library.clone(), BTreeMap::new(), BTreeMap::new())?;
    assert_eq!(export.report.omitted.assignments, 0);
    assert_eq!(export.report.omitted.settings, 1);
    assert!(!std::str::from_utf8(&export.bytes)?.contains("approved_for"));
    let restored = archive::decode(&export.bytes)?
        .stage(&Names::default())?
        .library;
    for id in [model, KEYBOARD] {
        assert_eq!(
            restored.products[&id].entries,
            library.products[&id].entries
        );
    }
    assert_eq!(restored.profiles, library.profiles);
    assert!(turn::Rule::saved(pid, &restored.products[&model]).is_empty());
    Ok(())
}

#[test]
fn exports_exclude_private_data_automatic_actions_and_all_dependent_calls() -> Result<()> {
    let mut lib = sample()?;
    let p = &mut lib.profiles[0];
    p.smart = true;
    p.games = "private-game.exe".into();
    p.maps.insert(
        9,
        Binding {
            value: 701,
            ..local_macro()
        },
    );
    p.macro_names.insert(9, "Tap".into());
    lib.onboard.insert(1, "Desk".into());
    lib.selected.insert(Target::Mouse, "Desk".into());
    lib.stored_slots.insert(1, Slot::named(1, "private-slot"));
    lib.macros[0]
        .steps
        .push(Step::RunCommand("private-command".into()));
    for (name, step) in [
        ("Text", Step::Text("private-secret".into())),
        (
            "Launch",
            Step::Launch {
                website: false,
                target: "private-program.exe".into(),
            },
        ),
        (
            "Web",
            Step::Launch {
                website: true,
                target: "private-url".into(),
            },
        ),
        (
            "Choice",
            Step::Switch(Box::new(crate::bindings::switch::Action::Choose {
                lighting: false,
                source: serde_json::json!({"token":"private-source"}),
            })),
        ),
        ("Legacy", Step::LegacyMacro("private-unresolved".into())),
    ] {
        lib.macros.push(Sequence {
            name: name.into(),
            steps: vec![step],
        });
    }
    let set = lib.products.get_mut(&NAGA_V2).unwrap();
    set.onboard.insert(1, "Default".into());
    set.keymaps
        .entry(1)
        .or_default()
        .insert(1, "Default".into());
    let prefs = set.preferences.entry("Default".into()).or_default();
    prefs.insert(
        crate::wheel::key(),
        Preference::Wheel(Box::new(crate::wheel::Wheel {
            apps: vec!["private-browser.exe".into()],
            high_resolution_preference: true,
            ..Default::default()
        })),
    );
    prefs.insert(
        crate::wheel::option("Browser Detection"),
        Preference::Toggle(true),
    );
    prefs.insert(
        preference_key("Lighting", "Effects", "Quick Effect"),
        Preference::Choice("private-future-choice".into()),
    );
    prefs.insert(
        "program".into(),
        Preference::Turn(turn::Game {
            program: turn::Program::File("private-app.exe".into()),
            approved_for: Some(1),
        }),
    );
    prefs.insert(
        "private-url".into(),
        Preference::Choice("private-token".into()),
    );
    prefs.insert(
        outputs::ROUTE.into(),
        Preference::SpeakerPair(outputs::Pair {
            pid: 0x532,
            first: [1; 32],
            second: [2; 32],
        }),
    );
    let export = prepare(lib, BTreeMap::new(), BTreeMap::new())?;
    let text = std::str::from_utf8(&export.bytes)?;
    for private in [
        "private-",
        "approved_for",
        "onboard",
        "stored_slots",
        "RunCommand",
        "SpeakerPair",
        "Launch",
        "LegacyMacro",
    ] {
        assert!(!text.contains(private), "{private}");
    }
    assert_eq!(export.report.omitted.entries.macros, 7);
    assert_eq!(export.report.omitted.assignments, 3);
    assert_eq!(export.report.omitted.settings, 7);
    let trial = archive::decode(&export.bytes)?.stage(&Names::default())?;
    assert_eq!(trial.report.omitted, export.report.omitted);
    let restored = trial.library;
    assert_eq!(restored.macros.len(), 1);
    assert!(restored.folders.is_empty());
    assert!(!restored.profiles[0].smart && restored.profiles[0].games.is_empty());
    assert!(restored.profiles[0].macro_names.is_empty());
    assert_eq!(restored.profiles[0].maps.len(), 1);
    assert!(restored.products[&KEYBOARD].entries["Default"][1].is_empty());
    assert_eq!(restored.products[&KEYBOARD].entries["Default"][0].len(), 1);
    assert!(restored.selected.is_empty() && restored.onboard.is_empty());
    assert!(restored.products[&NAGA_V2].keymaps.is_empty());
    let prefs = &restored.products[&NAGA_V2].preferences["Default"];
    assert_eq!(prefs.len(), 1);
    assert_eq!(
        prefs[&crate::wheel::key()],
        Preference::Wheel(Box::default())
    );
    Ok(())
}

#[test]
fn preview_separates_duplicate_names_unknown_devices_and_broken_links() -> Result<()> {
    let export = example()?;
    let mut bundle = archive::decode(&export.bytes)?;
    let local = sample()?;
    let names = Names::new(&local, &BTreeMap::new(), &BTreeMap::new());
    // A locally saved "Tap" must not rescue a missing dependency.
    bundle.macros.remove(0);
    bundle.folders = bundle.folders.subset(&bundle.macros);
    bundle.manifest.counts.macros -= 1;
    let first = bundle
        .profiles
        .iter()
        .find(|(model, _)| *model == NAGA_V2)
        .unwrap()
        .clone();
    bundle.profiles.push(first.clone());
    bundle.profiles.push((0xffff, first.1));
    bundle.manifest.counts.profiles += 2;
    let mut t = Timeline::default();
    t.positions.insert(Output::Product(0xfffe), [0; 2]);
    bundle.studio = Some(exchange::Backup::new([("Unknown".into(), t)].into())?);
    bundle.manifest.counts.scenes += 1;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Trial.unsynapsed-backup");
    let bytes = archive::encode(&bundle)?;
    fs::write(&path, &bytes)?;
    let report = preview(&path, &names)?;
    assert_eq!(
        report.included,
        Counts {
            profiles: 1,
            macros: 1,
            scenes: 0
        }
    );
    assert_eq!(
        report.omitted.entries,
        Counts {
            profiles: 5,
            macros: 1,
            scenes: 1
        }
    );
    for status in [
        Status::Missing("Tap".into()),
        Status::Missing("Play".into()),
        Status::Unsupported(0xffff),
        Status::Unsupported(0xfffe),
    ] {
        assert!(report.rows.iter().any(|r| r.status == status), "{status:?}");
    }
    assert_eq!(
        report
            .rows
            .iter()
            .filter(|r| r.status == Status::Duplicate)
            .count(),
        2
    );
    let trial = archive::decode(&bytes)?.stage(&names)?;
    assert!(trial.library.products.is_empty());
    assert_eq!(trial.library.profiles.len(), 1);
    assert_eq!(trial.library.profiles[0].target, Target::Dock);
    assert_eq!(trial.library.macros, [local.macros[2].clone()]);
    assert_eq!(fs::read(&path)?, bytes);
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn repeated_or_circular_calls_and_empty_exports_never_guess_a_target() -> Result<()> {
    let mut lib = sample()?;
    lib.macros.push(lib.macros[0].clone());
    let export = prepare(lib, BTreeMap::new(), BTreeMap::new())?;
    assert_eq!(export.report.omitted.entries.macros, 3);
    let trial = archive::decode(&export.bytes)?.stage(&Names::default())?;
    assert!(trial.library.profiles[0].macro_names.is_empty());
    assert_eq!(trial.library.macros.len(), 1);
    let mut bundle = archive::decode(&example()?.bytes)?;
    bundle.macros[0].steps = vec![Step::Macro("Play".into())];
    let trial = archive::decode(&archive::encode(&bundle)?)?.stage(&Names::default())?;
    assert_eq!(trial.report.omitted.entries.macros, 2);
    assert_eq!(trial.report.omitted.entries.profiles, 2);
    assert_eq!(
        trial
            .report
            .rows
            .iter()
            .filter(|r| matches!(r.status, Status::Cycle(_)))
            .count(),
        2
    );
    let dir = tempfile::tempdir()?;
    let empty = prepare(Library::default(), BTreeMap::new(), BTreeMap::new())?;
    assert!(empty.report.included.empty());
    assert!(empty.write(dir.path()).is_err());
    assert_eq!(fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}

#[test]
fn reserved_editor_labels_cannot_hide_duplicate_names_or_private_fields() -> Result<()> {
    let mut bundle = archive::decode(&example()?.bytes)?;
    let Item::Device(device) = &mut bundle.profiles[0].1 else {
        unreachable!()
    };
    device.name = "On mouse".into();
    let mut duplicate = device.clone();
    duplicate.name = "On mouse (imported)".into();
    bundle.profiles.push((WIRED, Item::Device(duplicate)));
    bundle.manifest.counts.profiles += 1;
    let staged = archive::decode(&archive::encode(&bundle)?)?.stage(&Names::default())?;
    assert_eq!(staged.report.omitted.entries.profiles, 2);
    assert_eq!(staged.library.profiles.len(), 1);
    let Item::Device(device) = &mut bundle.profiles[0].1 else {
        unreachable!()
    };
    device.games = "private.exe".into();
    assert!(
        archive::decode(&archive::encode(&bundle)?)?
            .stage(&Names::default())
            .is_err()
    );
    Ok(())
}

#[test]
fn corrupt_oversized_or_unsupported_input_never_touches_existing_files() -> Result<()> {
    let export = example()?;
    let root = tempfile::tempdir()?;
    let library = root.path().join("library.json");
    let desktop = root.path().join("desktop.json");
    let backup = root.path().join("broken.unsynapsed-backup");
    fs::write(&library, "untouched profiles")?;
    fs::write(&desktop, "untouched settings")?;
    let names = Names::default();
    let mut damaged = export.bytes.clone();
    let position = damaged.windows(4).position(|s| s == b"Desk").unwrap();
    damaged[position] = b'X';
    for bytes in [
        b"".as_slice(),
        b"PK\x03\x04",
        br#"{"backup":{"path":"../desktop.json"}}"#,
        &export.bytes[..export.bytes.len() / 2],
        &damaged,
    ] {
        fs::write(&backup, bytes)?;
        let err = preview(&backup, &names)
            .err()
            .expect("accepted damaged backup");
        assert_eq!(problem(&err), Problem::Malformed);
        assert_eq!(fs::read(&backup)?, bytes);
    }
    fs::File::create(&backup)?.set_len(16 * 1024 * 1024 + 1)?;
    let err = preview(&backup, &names)
        .err()
        .expect("accepted oversized backup");
    assert_eq!(problem(&err), Problem::TooLarge);
    // Even a matching checksum cannot authorize credentials, commands or
    // nonportable fields, bypass version checks or override an inventory.
    for case in 0..12 {
        let mut invalid = archive::decode(&export.bytes)?;
        match case {
            0 => invalid.manifest.version += 1,
            1 => invalid.manifest.counts.macros += 1,
            2 => invalid.macros[0].steps = vec![Step::RunCommand("do not run".into())],
            3 => {
                invalid.macros[0].steps = vec![Step::Launch {
                    website: true,
                    target: "do not open".into(),
                }]
            }
            4 => {
                let Item::Device(p) = &mut invalid.profiles[0].1 else {
                    unreachable!()
                };
                p.games = "unapproved.exe".into();
            }
            5 => {
                let Item::Controls(p) = &mut invalid.profiles[2].1 else {
                    unreachable!()
                };
                p.preferences
                    .insert("token".into(), Preference::Choice("private".into()));
            }
            6 => invalid.manifest.omitted.entries.macros = usize::MAX,
            7 => {
                let Item::Device(p) = &mut invalid.profiles[0].1 else {
                    unreachable!()
                };
                p.macro_names.insert(2, "a".repeat(100));
            }
            8 => invalid.macros[0].steps = vec![Step::Text("private".into())],
            9 => {
                invalid.macros[0].steps = vec![Step::Switch(Box::new(
                    crate::bindings::switch::Action::Choose {
                        lighting: false,
                        source: serde_json::json!({"user":{"command":"private-command"}}),
                    },
                ))]
            }
            10 => {
                invalid.macros[0].steps = vec![Step::Launch {
                    website: false,
                    target: "private-program.exe".into(),
                }]
            }
            _ => invalid.macros[0].steps = vec![Step::LoopEnd],
        }
        let bytes = archive::encode(&invalid)?;
        fs::write(&backup, &bytes)?;
        let err = preview(&backup, &names)
            .err()
            .unwrap_or_else(|| panic!("accepted case {case}"));
        let expected = if case == 0 {
            Problem::Version
        } else {
            Problem::Malformed
        };
        assert_eq!(problem(&err), expected, "wrong error for {case}");
        assert_eq!(fs::read(&backup)?, bytes);
    }
    assert_eq!(fs::read_to_string(library)?, "untouched profiles");
    assert_eq!(fs::read_to_string(desktop)?, "untouched settings");
    assert_eq!(fs::read_dir(root.path())?.count(), 3);
    Ok(())
}

#[test]
fn snapshot_keeps_references_in_order_without_copying_excluded_payloads() -> Result<()> {
    let mut lib = sample()?;
    lib.macros.swap(0, 1);
    lib.macros.push(Sequence {
        name: "Private".into(),
        steps: vec![Step::Text("x".repeat(1024 * 1024))],
    });
    let copy = snapshot(&lib);
    assert_eq!(copy.excluded, ["Private"]);
    assert_eq!(copy.library.macros, lib.macros[..3]);
    let export = prepare_cancellable(copy, BTreeMap::new(), BTreeMap::new(), || false)?;
    assert_eq!(export.report.omitted.entries.macros, 1);
    let trial = archive::decode(&export.bytes)?.stage(&Names::default())?;
    assert_eq!(trial.library.macros, lib.macros[..3]);
    // An excluded macro still makes a same-named target ambiguous.
    lib.macros.last_mut().unwrap().name = "Tap".into();
    let copy = prepare_cancellable(snapshot(&lib), BTreeMap::new(), BTreeMap::new(), || false)?;
    let owned = prepare(lib, BTreeMap::new(), BTreeMap::new())?;
    assert_eq!(copy.bytes, owned.bytes);
    assert_eq!(copy.report.omitted.entries.macros, 3);
    assert_eq!(copy.report.omitted.assignments, 2);
    Ok(())
}

#[test]
fn cancellation_during_preparation_or_preview_never_returns_a_partial_result() -> Result<()> {
    let calls = std::cell::Cell::new(0);
    let cancel = || {
        calls.set(calls.get() + 1);
        calls.get() == 5
    };
    assert!(
        prepare_cancellable(
            snapshot(&sample()?),
            BTreeMap::new(),
            BTreeMap::new(),
            cancel
        )
        .is_err()
    );
    assert!(calls.get() >= 5);
    calls.set(0);
    let dir = tempfile::tempdir()?;
    let export = example()?;
    let path = export.write(dir.path())?;
    assert!(preview_cancellable(&path, &Names::default(), cancel).is_err());
    assert_eq!(calls.get(), 5);
    assert_eq!(fs::read(&path)?, export.bytes);
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn simultaneous_backups_never_share_a_file_or_contend_with_editor_saves() -> Result<()> {
    use std::{sync::Barrier, thread};
    use unsynapsed_base::storage;
    let dir = tempfile::tempdir()?;
    let library = dir.path().join("library.json");
    let desktop = dir.path().join("desktop.json");
    let _library_lock = storage::lock(&library)?;
    let _desktop_lock = storage::lock(&desktop)?;
    let original = sample()?;
    let mut updated = original.clone();
    updated.profiles[0].name = "Edited later".into();
    storage::persist_checked(&library, None, &original)?;
    storage::persist_checked(&desktop, None, "private")?;
    let old_library = fs::read(&library)?;
    let old_desktop = fs::read(&desktop)?;
    let start = Barrier::new(3);
    let writer = || -> Result<PathBuf> {
        start.wait();
        let export = prepare(original.clone(), BTreeMap::new(), BTreeMap::new())?;
        let path = export.write(dir.path())?;
        let checked = preview(&path, &Names::default())?;
        assert_eq!(checked.included, export.report.included);
        assert_eq!(
            archive::decode(&fs::read(&path)?)?
                .stage(&Names::default())?
                .library,
            original
        );
        Ok(path)
    };
    thread::scope(|scope| -> Result<()> {
        let first = scope.spawn(writer);
        let second = scope.spawn(writer);
        start.wait();
        storage::persist_checked(&library, Some(&old_library), &updated)?;
        storage::persist_checked(&desktop, Some(&old_desktop), "private newer")?;
        assert_ne!(first.join().unwrap()?, second.join().unwrap()?);
        Ok(())
    })?;
    assert_eq!(fs::read(&library)?, serde_json::to_vec_pretty(&updated)?);
    assert_eq!(
        fs::read(&desktop)?,
        serde_json::to_vec_pretty("private newer")?
    );
    // Two settings files, two locks and two numbered backups. No staged data.
    assert_eq!(fs::read_dir(dir.path())?.count(), 6);
    Ok(())
}

#[test]
fn only_regular_local_files_are_eligible() -> Result<()> {
    let root = tempfile::tempdir()?;
    let export = example()?;
    let names = Names::default();
    let path = root.path().join("workspace.json");
    fs::write(&path, &export.bytes)?;
    assert!(preview(&path, &names).is_err());
    assert!(preview(Path::new("relative.unsynapsed-backup"), &names).is_err());
    assert!(export.write(Path::new("relative")).is_err());
    let folder = root.path().join("subfolder.unsynapsed-backup");
    fs::create_dir(&folder)?;
    assert!(preview(&folder, &names).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let link = root.path().join("link.unsynapsed-backup");
        symlink(&path, &link)?;
        assert!(preview(&link, &names).is_err());
        assert!(export.write(&link).is_err());
    }
    Ok(())
}

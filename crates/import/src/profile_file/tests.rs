use super::*;
use crate::{
    bindings::{ActionKind, Binding, Sequence, Step},
    model::{DOCK, DONGLE, NAGA_V2, Profile, Slot, Target, WIRED, route},
    product::{Profiles, StageOptions},
};
use serde_json::{Value, json};

#[test]
fn naga_sharing_selects_one_editor_and_never_includes_the_other_ones_macros() -> Result<()> {
    let ble = 0x00e9;
    let mut source = sample();
    let catalog = source.products.entry(WIRED).or_default();
    catalog
        .entries
        .insert("Tournament".into(), Default::default());
    catalog.settings.insert(
        "Tournament".into(),
        [(
            ble,
            [("ble-sleep".into(), crate::catalog::Value::Sleep(300))].into(),
        )]
        .into(),
    );
    let dir = tempfile::tempdir()?;
    let mut file = File::library(&source, ble)?;
    assert_eq!(file.editor(), ble);
    assert_eq!(file.options.model, WIRED);
    for row in &mut file.options.rows {
        row.select(row.name == "Tournament");
        assert!(row.assignments.is_empty());
    }
    let path = file.export(dir.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(data["profiles"][0]["Controls"]["name"], "Tournament");
    assert_eq!(data["macros"], json!([]));
    for pid in [WIRED, DONGLE] {
        assert!(File::open(&path, Some(pid)).is_err());
    }
    let file = File::open(&path, Some(ble))?;
    let (copy, report) = file.merge(&Library::default(), route(WIRED).model)?;
    assert!(report.contains("Tournament"));
    assert!(copy.profiles.is_empty() && copy.macros.is_empty());
    assert!(copy.products[&WIRED].entries.contains_key("Tournament"));
    assert!(!copy.products.contains_key(&ble));
    assert_eq!(
        copy.products[&WIRED].settings["Tournament"],
        source.products[&WIRED].settings["Tournament"]
    );

    let path = File::library(&source, DONGLE)?.export(dir.path())?;
    assert_eq!(File::open(&path, Some(WIRED))?.editor(), WIRED);
    assert!(File::open(&path, Some(ble)).is_err());
    let dedicated: Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert!(!dedicated["macros"].as_array().unwrap().is_empty());
    data["profiles"]
        .as_array_mut()
        .unwrap()
        .push(dedicated["profiles"][1].clone());
    fs::write(&path, serde_json::to_vec(&data)?)?;
    assert!(File::open(&path, None).is_err());
    Ok(())
}

#[test]
fn a_numbered_alias_must_leave_room_for_an_equivalent_original() -> Result<()> {
    let ble = 0x00e9;
    let model = route(WIRED).model;
    let mut source = Library::default();
    let mut saved = Library::default();
    let mut catalog = Profiles {
        selected: "Desk".into(),
        entries: Default::default(),
        ..Default::default()
    };
    for name in ["Desk", "Desk (2)"] {
        source.profiles.push(Profile {
            name: name.into(),
            ..Default::default()
        });
        catalog.entries.insert(name.into(), Default::default());
    }
    source.products.insert(WIRED, catalog.clone());
    catalog.entries.remove("Desk (2)");
    catalog.settings.insert(
        "Desk".into(),
        [(
            ble,
            [("ble-sleep".into(), crate::catalog::Value::Sleep(300))].into(),
        )]
        .into(),
    );
    saved.products.insert(WIRED, catalog);
    saved.profiles.push(Profile {
        name: "Desk".into(),
        maps: [(4, Binding::default())].into(),
        ..Default::default()
    });
    for editor in [WIRED, ble] {
        let dir = tempfile::tempdir()?;
        let path = File::library(&source, editor)?.export(dir.path())?;
        let apply = |before| File::open(&path, Some(editor))?.merge(before, model);
        let (result, _) = apply(&saved)?;
        let names: BTreeSet<_> = if editor == WIRED {
            assert_eq!(result.products, saved.products);
            assert_eq!(result.profiles[0], saved.profiles[0]);
            result.profiles.iter().map(|p| p.name.as_str()).collect()
        } else {
            assert_eq!(result.profiles, saved.profiles);
            let set = &result.products[&WIRED];
            assert_eq!(set.selected, "Desk");
            assert_eq!(set.settings, saved.products[&WIRED].settings);
            set.entries.keys().map(String::as_str).collect()
        };
        assert_eq!(names, ["Desk", "Desk (2)", "Desk (3)"].into());
        assert_eq!(apply(&result)?.0, result);
    }
    Ok(())
}

#[test]
fn plain_profile_copies_stay_separate_from_pending_switches_in_the_same_editor() -> Result<()> {
    use crate::model::switches::{Button, Hint, Local, Reference};
    const BLE: u16 = 0x00e9;
    let mut lib = Library::default();
    lib.profiles.push(Profile {
        name: "Desk".into(),
        ..Default::default()
    });
    lib.products.insert(
        WIRED,
        Profiles {
            selected: "Desk".into(),
            entries: [("Desk".into(), Default::default())].into(),
            ..Default::default()
        },
    );
    for owner in [WIRED, BLE] {
        lib.pending_switches = vec![Hint {
            source: Local {
                model: owner,
                name: "Desk".into(),
            },
            source_id: Some("private-guid".into()),
            button: if owner == BLE {
                Button::Catalog {
                    input: "ScrollButton".into(),
                    shift: false,
                }
            } else {
                Button::Mouse(3)
            },
            target: Reference {
                model: owner,
                id: "target".into(),
                lighting: None,
            },
            suggestion: None,
        }];
        for editor in [WIRED, BLE] {
            let dir = tempfile::tempdir()?;
            let export = File::library(&lib, editor)?;
            assert_eq!(
                export
                    .options
                    .warnings
                    .iter()
                    .any(|w| w.contains("Pending profile switches")),
                editor == owner
            );
            let path = export.export(dir.path())?;
            assert!(!fs::read_to_string(&path)?.contains("private-guid"));
            let import = |old| File::open(&path, Some(editor))?.merge(old, route(WIRED).model);
            let (after, _) = import(&lib)?;
            assert_eq!(after.pending_switches, lib.pending_switches);
            assert_eq!(import(&after)?.0, after);
            if editor != owner {
                assert_eq!(after, lib);
                continue;
            }
            let added = Local {
                model: editor,
                name: "Desk (2)".into(),
            };
            assert!(added.exists(&after));
            assert!(after.pending_switches[0].vacant(&after));
            if editor == BLE {
                assert_eq!(after.profiles, lib.profiles);
            } else {
                assert_eq!(after.products, lib.products);
            }
        }
    }
    Ok(())
}

pub(super) fn sample() -> Library {
    let mut p = Profile {
        name: "Tournament".into(),
        ..Profile::default()
    };
    p.maps.insert(
        2,
        Binding {
            kind: ActionKind::MacroRepeat,
            value: 503,
            ..Binding::default()
        },
    );
    p.macro_names.insert(2, "Intro".into());
    p.maps.insert(3, Binding::default());
    let mut lib = Library {
        profiles: vec![p, Profile::default()],
        macros: vec![
            Sequence {
                name: "Intro".into(),
                steps: vec![Step::Macro("Tap".into())],
            },
            Sequence {
                name: "Tap".into(),
                steps: vec![Step::Down(4), Step::Up(4)],
            },
            Sequence {
                name: "Private".into(),
                steps: vec![Step::Text("Not shared".into())],
            },
        ],
        onboard: [(1, "Tournament".into())].into(),
        stored_slots: [(1, Slot::named(1, "Mouse name"))].into(),
        selected: [(Target::Mouse, "Tournament".into())].into(),
        ..Library::default()
    };
    let folder = lib.folders.add(&[], "Favorites").unwrap();
    lib.folders.place("Tap", &folder).unwrap();
    lib
}

#[test]
fn dense_action_lists_round_trip_through_the_writer_and_older_folderless_files() -> Result<()> {
    let mut lib = sample();
    lib.macros[1].steps = (0..2048)
        .flat_map(|_| [Step::Down(4), Step::Delay(1), Step::Up(4)])
        .collect();
    let dir = tempfile::tempdir()?;
    let path = File::library(&lib, DONGLE)?.export(dir.path())?;
    let mut bytes: Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert!(bytes.get("folders").is_some());
    for legacy in [false, true] {
        if legacy {
            bytes.as_object_mut().unwrap().remove("folders");
            fs::write(&path, serde_json::to_vec(&bytes)?)?;
        }
        let file = File::open(&path, Some(DONGLE))?;
        assert_eq!(file.editor(), WIRED);
        let (imported, _) = file.merge(&Library::default(), route(WIRED).model)?;
        assert_eq!(
            imported.macros.iter().find(|m| m.name == "Tap"),
            Some(&lib.macros[1])
        );
        assert_eq!(imported.folders.is_empty(), legacy);
    }
    Ok(())
}

#[test]
fn a_desktop_profile_action_never_transfers_its_program_or_device_approval() -> Result<()> {
    use crate::bindings::switch::{Action, Local, Scene};
    let dir = tempfile::tempdir()?;
    let mut source = sample();
    let local = Step::Switch(Box::new(Action::Local(Box::new(Local {
        model: NAGA_V2,
        name: "Alternate".into(),
        program: [3; 32],
        approval: [5; 32],
        scene: Some(Scene {
            target: unsynapsed_engine::studio::Output::Mouse,
            name: "Green".into(),
            revision: [4; 32],
        }),
    }))));
    source.macros[1].steps = vec![local.clone()];
    let export = File::library(&source, WIRED)?;
    assert_eq!(
        export.options.warnings,
        [crate::bindings::switch::REVIEW_LOCAL]
    );
    let path = export.export(dir.path())?;
    let mut bytes: Value = serde_json::from_slice(&fs::read(&path)?)?;
    for word in ["program", "approval", "revision"] {
        assert!(!bytes["macros"].to_string().contains(word));
    }
    let expected = Step::Switch(Box::new(Action::Choose {
        lighting: false,
        source: json!({
            "targetModel": NAGA_V2, "localProfile": "Alternate", "localLighting": "Green",
        }),
    }));
    for explicit in [false, true] {
        if explicit {
            let tap = bytes["macros"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|s| s["name"] == "Tap")
                .unwrap();
            tap["steps"] = json!([local]);
            fs::write(&path, serde_json::to_vec(&bytes)?)?;
        }
        let file = File::open(&path, None)?;
        assert_eq!(
            file.options.warnings,
            [crate::bindings::switch::REVIEW_LOCAL]
        );
        let (copy, _) = file.merge(&Library::default(), route(WIRED).model)?;
        assert_eq!(
            copy.macros.iter().find(|m| m.name == "Tap").unwrap().steps,
            std::slice::from_ref(&expected)
        );
        let (again, _) = File::open(&path, None)?.merge(&copy, route(WIRED).model)?;
        assert_eq!(again, copy);
    }
    assert_eq!(source.macros[1].steps, [local]);
    Ok(())
}

#[test]
fn transfer_counts_are_checked_before_decoding_any_profile_or_action() -> Result<()> {
    let file = tempfile::NamedTempFile::with_suffix(".unsynapsed")?;
    let doc = json!({"profiles":[0], "macros":vec![json!({"steps":[]});4097]});
    fs::write(file.path(), serde_json::to_vec(&doc)?)?;
    let error = File::open(file.path(), None).err().unwrap();
    assert_eq!(error.to_string(), "Too many macros");
    Ok(())
}

#[test]
fn the_profile_limit_applies_to_the_selected_file_and_never_to_the_library() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut source = Library::default();
    let set = source.products.entry(NAGA_V2).or_default();
    for n in 1..=MAX_PROFILES {
        set.entries.insert(format!("Work {n}"), Default::default());
    }
    let mut picker = File::library(&source, NAGA_V2)?;
    assert_eq!(picker.options.rows.len(), MAX_PROFILES + 1);
    for row in &mut picker.options.rows {
        row.select(row.name == "Work 512");
    }
    let path = picker.export(dir.path())?;
    let one = File::open(&path, None)?;
    assert_eq!(one.options.rows.len(), 1);
    assert_eq!(one.options.rows[0].name, "Work 512");
    let mut picker = File::library(&source, NAGA_V2)?;
    picker.options.rows[0].select(false);
    let path = picker.export(dir.path())?;
    assert_eq!(File::open(&path, None)?.options.rows.len(), MAX_PROFILES);
    let over = File::library(&source, NAGA_V2)?
        .export(dir.path())
        .unwrap_err();
    assert!(over.to_string().contains("512"));
    let mut data: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let profiles = data["profiles"].as_array_mut().unwrap();
    let mut extra = profiles[0].clone();
    extra["Controls"]["name"] = json!("Extra");
    profiles.push(extra);
    fs::write(&path, serde_json::to_vec(&data)?)?;
    assert!(
        File::open(&path, None)
            .err()
            .unwrap()
            .to_string()
            .contains("512")
    );
    Ok(())
}

#[test]
fn turn_paths_are_opt_in_and_source_approval_never_changes_local_identity() -> Result<()> {
    use crate::{
        catalog::turn::{Game, Program},
        product::{Assignment as Button, Preference},
    };
    let dir = tempfile::tempdir()?;
    let model = PRODUCTS[&235].model;
    let path = dir.path().join("private-path").join("game.exe");
    let key = Game::field("Button4", false);
    let source = |program: Program, approved_for, value| {
        let mut library = Library::default();
        let set = library.products.entry(model).or_default();
        set.entries.get_mut("Default").unwrap()[0].insert(
            "Button4".into(),
            Button {
                binding: Binding {
                    value,
                    ..Binding::new(ActionKind::Perfect180)
                },
                name: None,
            },
        );
        Game::save(
            set,
            "Button4",
            false,
            Some(Game {
                program,
                approved_for,
            }),
        );
        library
    };
    let approved = source(Program::File(path.clone()), Some(model), 2050);
    for with_path in [false, true] {
        for approval in [None, Some(model)] {
            let folder = tempfile::tempdir()?;
            let original = source(Program::File(path.clone()), approval, 2050);
            let mut share = File::library(&original, model)?;
            assert_eq!(
                share.options.rows[0].turn_paths,
                std::slice::from_ref(&path)
            );
            assert!(!share.options.include_turn_paths);
            share.options.include_turn_paths = with_path;
            let file = share.export(folder.path())?;
            let text = fs::read_to_string(&file)?;
            assert_eq!(text.contains("private-path"), with_path);
            assert!(!text.contains("approved_for"));
            if with_path {
                // A file made by an older version could include a source PID.
                let mut old: Value = serde_json::from_str(&text)?;
                old["profiles"][0]["Controls"]["preferences"][&key]["Turn"]["approved_for"] =
                    json!(model);
                fs::write(&file, serde_json::to_vec(&old)?)?;
            }
            let import = |destination: &Library, include| -> Result<Library> {
                let mut incoming = File::open(&file, Some(model))?;
                assert!(!incoming.options.include_turn_paths);
                incoming.options.include_turn_paths = include;
                Ok(incoming.merge(destination, route(DOCK).model)?.0)
            };
            for include in [false, true] {
                let new = import(&Library::default(), include)?;
                assert_eq!(import(&new, include)?, new);
                assert_eq!(import(&approved, include)?, approved);
                let set = &new.products[&model];
                let game = set.preferences.get("Default (2)").and_then(|s| s.get(&key));
                if with_path && include {
                    assert_eq!(
                        game,
                        Some(&Preference::Turn(Game {
                            program: Program::File(path.clone()),
                            approved_for: None,
                        }))
                    );
                } else {
                    assert!(game.is_none());
                }
                let different = source(Program::File(path.clone()), Some(model), 1900);
                let changed = import(&different, include)?;
                assert_eq!(changed.products[&model].entries.len(), 2);
                assert_eq!(import(&changed, include)?, changed);
                assert_eq!(
                    Game::saved(&changed.products[&model], "Button4", false)
                        .unwrap()
                        .approved_for,
                    Some(model)
                );
            }
        }
    }
    // Built-in game IDs have no private path, but also never confer approval.
    let preset = source(Program::Preset("valorant".into()), Some(model), 2050);
    let file = File::library(&preset, model)?.export(dir.path())?;
    let text = fs::read_to_string(&file)?;
    assert!(text.contains("valorant") && !text.contains("approved_for"));
    assert_eq!(
        File::open(&file, None)?
            .merge(&preset, route(DOCK).model)?
            .0,
        preset
    );
    Ok(())
}

#[test]
fn imported_device_profiles_cannot_shadow_live_editor_names() -> Result<()> {
    for (pid, target, name) in [
        (WIRED, Target::Mouse, "On mouse"),
        (DOCK, Target::Dock, "On dock"),
    ] {
        let dir = tempfile::tempdir()?;
        let profile = Profile {
            name: name.into(),
            target,
            ..Profile::default()
        };
        let source = Library {
            profiles: vec![profile.clone()],
            ..Library::default()
        };
        let mut before = Library::default();
        before.profiles.push(Profile {
            name: format!("{name} (imported)"),
            low: 20,
            ..profile
        });
        let path = File::library(&source, pid)?.export(dir.path())?;
        let import = |lib: &Library| File::open(&path, Some(pid))?.merge(lib, route(DOCK).model);
        let (result, _) = import(&before)?;
        assert_eq!(result.profiles.len(), 2);
        assert_eq!(result.profiles[1].name, format!("{name} (imported) (2)"));
        assert_eq!(import(&result)?.0, result);
    }
    Ok(())
}

#[test]
fn profile_selection_carries_dependencies_and_never_slot_ids_or_launch_privileges() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = sample();
    let mut file = File::library(&source, WIRED)?;
    file.options.rows[1].select(false);
    let path = file.export(dir.path())?;
    let text = fs::read_to_string(&path)?;
    for secret in [
        "Not shared",
        "Private",
        "Desktop",
        "Mouse name",
        "503",
        "stored_slots",
        "onboard",
    ] {
        assert!(!text.contains(secret), "{secret}");
    }
    assert!(File::open(&path, Some(DOCK)).is_err());
    let file = File::open(&path, Some(WIRED))?;
    let (imported, _) = file.merge(&Library::default(), route(DOCK).model)?;
    assert_eq!(imported.macros.len(), 2);
    assert_eq!(imported.profiles.len(), 1);
    let p = &imported.profiles[0];
    assert_eq!(p.maps[&2].value, 0);
    assert_eq!(p.macro_names[&2], "Intro");
    assert_eq!(imported.folders.entries["Tap"], vec!["Favorites"]);
    assert!(
        imported.stored_slots.is_empty()
            && imported.onboard.is_empty()
            && imported.selected.is_empty()
    );
    assert_eq!(
        File::open(&path, None)?
            .merge(&imported, route(DOCK).model)?
            .0,
        imported
    );
    Ok(())
}

#[test]
fn portable_import_renames_missing_shortcut_targets_and_relinks_the_whole_profile() -> Result<()> {
    let mut source = sample();
    source.profiles[0].maps.get_mut(&2).unwrap().value = 0;
    let file = File::library(&source, WIRED)?;
    let choices = crate::model::reuse::Choices::protecting(
        ["Intro".into(), "Tap".into(), "Tap (2)".into()].into(),
    );
    let merge = |before: &Library| file.merge_selected(before, route(WIRED).model, &choices);
    let (after, _) = merge(&Library::default())?;
    assert_eq!(after.profiles[0].macro_names[&2], "Intro (2)");
    let caller = after.macros.iter().find(|m| m.name == "Intro (2)").unwrap();
    assert_eq!(caller.steps, [Step::Macro("Tap (3)".into())]);
    assert_eq!(after.folders.entries["Tap (3)"], ["Favorites"]);
    assert_eq!(merge(&after)?.0, after);
    Ok(())
}

#[test]
fn omitting_a_macro_drops_its_binding_and_unused_dependencies_on_either_side() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = sample();
    for on_export in [true, false] {
        let mut file = File::library(&source, WIRED)?;
        if on_export {
            file.options.rows[0].assignments[0].enabled = false;
        }
        let folder = dir.path().join(if on_export { "export" } else { "import" });
        let path = file.export(&folder)?;
        let mut selected = File::open(&path, None)?;
        if !on_export {
            selected.options.rows[0].assignments[0].enabled = false;
        }
        let (imported, _) = selected.merge(&Library::default(), route(DOCK).model)?;
        assert!(imported.macros.is_empty() && imported.folders.is_empty());
        assert_eq!(
            imported.profiles[0]
                .maps
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            vec![3]
        );
        assert!(imported.profiles[0].macro_names.is_empty());
    }
    Ok(())
}

#[test]
fn same_name_different_steps_relink_through_nested_call_and_keep_local_selection() -> Result<()> {
    let mut before = sample();
    before.macros[1].steps = vec![Step::Down(7), Step::Up(7)];
    let (after, _) = File::library(&sample(), WIRED)?.merge(&before, route(DOCK).model)?;
    assert_eq!(before.onboard, after.onboard);
    assert_eq!(before.selected, after.selected);
    assert_eq!(before.stored_slots, after.stored_slots);
    assert_eq!(&after.profiles[..before.profiles.len()], &before.profiles);
    let new = after.profiles.last().unwrap();
    assert_eq!(new.name, "Tournament (2)");
    assert_eq!(new.macro_names[&2], "Intro (2)");
    let seq = after.macros.iter().find(|s| s.name == "Intro (2)").unwrap();
    assert_eq!(seq.steps, vec![Step::Macro("Tap (2)".into())]);
    assert_eq!(
        File::library(&sample(), WIRED)?
            .merge(&after, route(DOCK).model)?
            .0,
        after
    );
    Ok(())
}

#[test]
fn catalog_rejects_malformed_stages_wrong_sensor_and_slot_claims() -> Result<()> {
    use crate::catalog::Value as Setting;
    let dir = tempfile::tempdir()?;
    let mut p = Profiles::default();
    let key = "Default".to_owned();
    p.settings
        .entry(key.clone())
        .or_default()
        .entry(NAGA_V2)
        .or_default()
        .insert(
            "DPI stages".into(),
            Setting::Stages {
                count: 1,
                active: 1,
                dpi: [[500; 2]; 5],
            },
        );
    p.stage_options.entry(key).or_default().insert(
        NAGA_V2,
        StageOptions {
            disabled: vec![[800; 2]],
            active: 0,
            split: vec![true],
            ..Default::default()
        },
    );
    let mut lib = Library::default();
    lib.products.insert(NAGA_V2, p);
    let path = File::library(&lib, NAGA_V2)?.export(dir.path())?;
    let content: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let (back, _) = File::open(&path, None)?.merge(&lib, route(DOCK).model)?;
    assert_eq!(back, lib);
    for (pointer, v) in [
        (format!("/stages/{NAGA_V2}/active"), json!(1)),
        (
            format!("/settings/{NAGA_V2}/DPI stages/Stages/count"),
            json!(0),
        ),
        (
            format!("/settings/{NAGA_V2}/DPI stages/Stages/dpi/0/0"),
            json!(50000),
        ),
        (
            format!("/settings/{NAGA_V2}/DPI stages"),
            json!({"Rotation":[false,0]}),
        ),
    ] {
        let mut modified = content.clone();
        *modified["profiles"][0]["Controls"]
            .pointer_mut(&pointer)
            .unwrap() = v;
        fs::write(&path, serde_json::to_vec(&modified)?)?;
        assert!(File::open(&path, None).is_err(), "{pointer}");
    }
    let mut modified = content;
    modified["stored_slots"] = json!({"1":"Profile"});
    fs::write(&path, serde_json::to_vec(&modified)?)?;
    assert!(File::open(&path, None).is_err());
    Ok(())
}

#[test]
fn switchblade_profile_keeps_icons_and_bindings_together_only_on_matching_models() -> Result<()> {
    use crate::catalog::switchblade::{KEY, Screens, Target as Display};
    use crate::product::{Assignment, Preference};

    let dir = tempfile::tempdir()?;
    for pid in [0x0114, 0x0116] {
        let mut lib = Library::default();
        let set = lib.products.entry(pid).or_default();
        let mut screens = Screens::blank(Display::PANEL);
        let key = Display::keys().last().unwrap();
        screens.set(key, Screens::blank(key).get(key).cloned())?;
        set.preferences
            .entry("Default".into())
            .or_default()
            .insert(KEY.into(), Preference::Switchblade(Box::new(screens)));
        set.entries.get_mut("Default").unwrap()[0]
            .insert("SWITCHBLADE_10".into(), Assignment::default());
        let path = File::library(&lib, pid)?.export(dir.path())?;
        let (back, _) = File::open(&path, Some(pid))?.merge(&lib, route(DOCK).model)?;
        assert_eq!(back, lib);
        assert!(File::open(&path, Some(0x0210)).is_err());
        let mut data: Value = serde_json::from_slice(&fs::read(&path)?)?;
        for bad in 0..3 {
            let mut import = data.clone();
            let item = &mut import["profiles"][0]["Controls"];
            match bad {
                0 => item["buttons"].as_array_mut().unwrap().swap(0, 1),
                1 => {
                    let screens = item["preferences"]
                        .as_object_mut()
                        .unwrap()
                        .remove(KEY)
                        .unwrap();
                    item["preferences"]["typo"] = screens;
                }
                _ => item["preferences"][KEY] = json!({"Choice": "Other"}),
            }
            fs::write(&path, serde_json::to_vec(&import)?)?;
            assert!(File::open(&path, None).is_err());
        }
        data["model"] = json!(0x0210);
        data["profiles"][0]["Controls"]["buttons"] = json!([{}, {}]);
        fs::write(&path, serde_json::to_vec(&data)?)?;
        assert!(File::open(&path, None).is_err());
    }
    Ok(())
}

#[test]
fn mouse_button_sessions_are_inactive_and_connection_specific_after_sharing() -> Result<()> {
    use crate::product::Assignment;
    use unsynapsed_engine::game_keys::{assignments, mouse_ports};
    for pid in [0x15, 0x1f, 0x25, 0x2e, 0x36, 0x3e, 0x3f, 0x40, 0x44, 0x45] {
        let other = if pid == mouse_ports::EPIC_DOCK {
            mouse_ports::EPIC_WIRED
        } else {
            mouse_ports::EPIC_DOCK
        };
        let temp = tempfile::tempdir()?;
        let p = &crate::catalog::PRODUCTS[&pid];
        let mut source = Library::default();
        let set = source.products.entry(pid).or_default();
        set.copy_active("Thumbs".into(), false);
        let layer = &mut set.entries.get_mut("Thumbs").unwrap()[0];
        for b in &p.layout().buttons {
            if mouse_ports::physical_only(p, b) && b.editable(p) {
                layer.insert(
                    b.id.clone(),
                    Assignment {
                        binding: Binding {
                            value: 9,
                            ..Binding::new(ActionKind::Shortcut)
                        },
                        name: None,
                    },
                );
            }
        }
        assert_eq!(
            layer.len(),
            match pid {
                0x25 | 0x36 => 6,
                0x44 => 2,
                0x45 => 8,
                0x3e | 0x40 => 14,
                0x3f => 20,
                _ => 12,
            }
        );
        if mouse_ports::tilt(pid) {
            // Distinct actions also catch swapping the two tilt directions.
            layer.get_mut("ScrollLeft").unwrap().binding.mods = 1;
            let right = layer.get_mut("ScrollRight").unwrap();
            right.binding = Binding {
                value: 0,
                count: 2,
                ..Binding::new(ActionKind::MacroRepeat)
            };
            right.name = Some("Tap".into());
            source.macros.push(Sequence {
                name: "Tap".into(),
                steps: vec![Step::Down(27), Step::Up(27)],
            });
        }
        if mouse_ports::dock(pid) {
            // One direction uses a separate, explicitly started session.
            // Preserve the opposite direction's original extra action.
            layer.get_mut("ScrollUp").unwrap().binding = Binding::new(ActionKind::Disabled);
        }
        let path = File::library(&source, pid)?.export(temp.path())?;
        assert!(File::open(&path, Some(other)).is_err());
        let import = |lib: &Library| File::open(&path, Some(pid))?.merge(lib, route(DOCK).model);
        let (copy, _) = import(&Library::default())?;
        let back = &copy.products[&pid];
        assert_eq!(
            back.entries["Thumbs"],
            source.products[&pid].entries["Thumbs"]
        );
        assert_eq!(back.selected, "Default");
        assert!(back.onboard.is_empty());
        assert_eq!(copy.macros, source.macros);
        assert!(back.validate());
        // Only the ordinary wired pointer remains available to game links.
        assert_eq!(
            assignments::linkable_profile(p, true, back, "Thumbs"),
            !mouse_ports::dock(pid)
        );
        assert!(!copy.products.contains_key(&other));
        assert_eq!(import(&copy)?.0, copy);
    }
    Ok(())
}

#[test]
fn local_stage_profile_round_trip_validates_the_sensor_and_active_row() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pid = 0x46;
    let mut lib = Library::default();
    let set = lib.products.entry(pid).or_default();
    set.stage_options
        .entry("Default".into())
        .or_default()
        .insert(
            pid,
            StageOptions {
                local: vec![[800; 2], [1600; 2]],
                active: 1,
                ..Default::default()
            },
        );
    set.settings
        .entry("Default".into())
        .or_default()
        .entry(pid)
        .or_default()
        .insert("DPI".into(), crate::catalog::Value::Dpi(1600, 1600));
    let path = File::library(&lib, pid)?.export(dir.path())?;
    let (back, _) = File::open(&path, None)?.merge(&lib, route(DOCK).model)?;
    assert_eq!(back, lib);
    let content: Value = serde_json::from_slice(&fs::read(&path)?)?;
    for (field, replacement) in [
        ("active", json!(2)),
        ("local/0/0", json!(50000)),
        ("disabled", json!([[800, 800]])),
    ] {
        let mut bad = content.clone();
        *bad["profiles"][0]["Controls"]
            .pointer_mut(&format!("/stages/{pid}/{field}"))
            .unwrap() = replacement;
        fs::write(&path, serde_json::to_vec(&bad)?)?;
        assert!(File::open(&path, None).is_err());
    }
    Ok(())
}

#[test]
fn exported_mouse_slot_with_both_layers_becomes_an_importable_file() -> Result<()> {
    let (snapshot, warnings) =
        unsynapsed_engine::device::simulated_mouse(3, false).export_onboard(3)?;
    assert_eq!(warnings.len(), 1);
    let dir = tempfile::tempdir()?;
    let path = File::library(&snapshot, WIRED)?.export(dir.path())?;
    let (imported, _) =
        File::open(&path, Some(WIRED))?.merge(&Library::default(), route(DONGLE).model)?;
    assert_eq!(imported.macros.len(), 1);
    assert_eq!(imported.macros[0].steps, [Step::Down(4), Step::Up(4)]);
    assert!(imported.onboard.is_empty() && imported.stored_slots.is_empty());
    let p = &imported.profiles[0];
    assert_eq!(p.name, "Work");
    assert_eq!(p.hz, 500);
    assert_eq!(p.stages, [[1600, 1800]]);
    assert_eq!(p.mode, 2);
    assert!(!p.options.dim);
    assert_eq!(p.lights.len(), 3);
    assert_eq!(p.maps.len(), 2);
    for k in [64, 320] {
        assert_eq!(p.macro_names[&k], "Tap");
        assert_eq!((p.maps[&k].value, p.maps[&k].count), (0, 2));
    }
    Ok(())
}

#[test]
fn exported_catalog_slots_become_importable_files() -> Result<()> {
    for pid in [0xa7, 0xa4c, 0xa74, 0xa79] {
        let model = PRODUCTS[&pid].model;
        let snapshot = crate::catalog::onboard::exported_sample(pid)?;
        let dir = tempfile::tempdir()?;
        let path = File::library(&snapshot, model)?.export(dir.path())?;
        let (back, _) =
            File::open(&path, Some(model))?.merge(&Library::default(), route(DOCK).model)?;
        assert_eq!(back.macros, snapshot.macros);
        let (got, sent) = (&back.products[&model], &snapshot.products[&model]);
        assert_eq!(got.entries[&sent.selected], sent.entries[&sent.selected]);
        assert_eq!(got.settings, sent.settings);
    }
    Ok(())
}

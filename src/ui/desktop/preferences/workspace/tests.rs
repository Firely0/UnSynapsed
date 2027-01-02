//! Simulated power loss at every workspace save boundary.
use super::*;

fn files(dir: &tempfile::TempDir) -> Files {
    Files::for_desktop(&dir.path().join("desktop.json"), default_route().model).unwrap()
}

fn change() -> (Contents, Contents) {
    let model = NAGA_V2;
    let mut library = Library::default();
    let set = library.products.entry(model).or_default();
    set.entries.insert("Work".into(), Default::default());
    set.selected = "Work".into();
    let mut desktop = Preferences::default();
    let game = desktop.games.entry("demo.exe".into()).or_default();
    game.profile_lighting
        .insert(crate::studio::Output::model(model), "Work".into());
    let before = Contents {
        library: library.clone(),
        desktop: desktop.clone(),
    };
    let set = library.products.get_mut(&model).unwrap();
    set.entries.remove("Work");
    set.selected = "Default".into();
    desktop.follow_profile(&before, Group::Catalog(model), "Work", None);
    (before, Contents { library, desktop })
}

fn seed(files: &Files, before: &Contents) {
    persist_checked(&files.library, None, &before.library).unwrap();
    persist_checked(&files.desktop, None, &before.desktop).unwrap();
}

#[cfg(windows)]
#[test]
fn shortcut_permission_cannot_follow_a_rename_or_a_recreated_name() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pid = 0x02b4;
    let mut app = crate::ui::game_keys::hybrid_transition_tests::keyboard(pid);
    app.test_desktop(&dir);
    app.arm_hybrid_choice(
        pid,
        "Default",
        crate::game_input::blocking::hybrid::keys(true, false),
        true,
    )?;
    let before = Contents {
        desktop: app.desk.prefs.data.clone(),
        library: app.library.clone(),
    };
    let group = Group::Catalog(crate::catalog::PRODUCTS[&pid].model);
    for new in [Some("Office"), None] {
        let mut prefs = before.desktop.clone();
        prefs.follow_profile(&before, Group::Catalog(NAGA_V2), "Default", new);
        prefs.follow_profile(&before, group, "Other", new);
        assert!(!prefs.hybrid_profile_startups.is_empty());
        prefs.follow_profile(&before, group, "Default", new);
        assert!(prefs.hybrid_profile_startups.is_empty());
    }
    Ok(())
}

#[test]
fn a_reviewed_rename_preserves_exact_macro_slots_and_requires_new_playback_approval() -> Result<()>
{
    use crate::{
        bindings::{
            Sequence, Step,
            switch::{Action, Scene},
        },
        catalog::onboard::local::desktop as playback,
        studio::Output,
        ui::profiles::names::Action::Rename,
    };
    for (group, bluetooth) in [
        (Group::Dedicated(Target::Mouse), None),
        (Group::Catalog(NAGA_V2), None),
        (Group::Catalog(NAGA_V2), Some(0x00a9)),
        (Group::Catalog(0x0292), None),
        (Group::Catalog(0x0a74), None),
    ] {
        let dir = tempfile::tempdir()?;
        let files = files(&dir);
        let mut before = linked(&dir)?;
        let model = group.model();
        let key = Slot {
            id: 2,
            label: "Stored".into(),
            identity: Some([2; 16]),
        };
        if model == WIRED {
            before.library.profiles.push(Profile {
                name: "Work".into(),
                ..Default::default()
            });
            before.library.onboard.insert(2, "Work".into());
            before.library.stored_slots.insert(2, key.clone());
        } else {
            let set = before.library.products.entry(model).or_default();
            set.entries.insert("Work".into(), Default::default());
            set.onboard.insert(2, "Work".into());
            set.stored_slots.insert(2, key.clone());
        }
        let switch = |target, name: &str, id| {
            Step::Switch(Box::new(Action::Profile {
                model: target,
                name: name.to_owned(),
                bluetooth: bluetooth.filter(|_| model == target),
                slot: Slot {
                    identity: Some([id; 16]),
                    ..key.clone()
                },
                scene: Some(Scene {
                    target: Output::Mouse,
                    name: "Desk".into(),
                    revision: [7; 32],
                }),
            }))
        };
        let other = if model == WIRED { NAGA_V2 } else { WIRED };
        before.library.macros = vec![
            Sequence {
                name: "Switch".into(),
                steps: vec![switch(model, "Work", 2)],
            },
            Sequence {
                name: "Nested".into(),
                steps: vec![Step::Macro("Switch".into())],
            },
            Sequence {
                name: "Replaced".into(),
                steps: vec![switch(model, "Work", 8)],
            },
            Sequence {
                name: "Unrelated".into(),
                steps: vec![switch(other, "Work", 2)],
            },
        ];
        let revision = playback::revision("Nested", &before.library.macros)?;
        seed(&files, &before);
        let (mut app, script) = App::scripted(&Context::default());
        app.library = before.library.clone();
        app.test_desktop(&dir);
        app.open_sequence(app.library.macros[0].clone(), true);
        let rename = |app: &mut App| app.save_profile_name(group, Rename, "Work", "Office", None);
        app.seq.steps.push(Step::Delay(5));
        assert!(rename(&mut app).is_err());
        app.seq.steps.pop();
        rename(&mut app)?;
        assert!(app.import_modal() && !app.writing_import());
        app.confirm_workspace_review(false)?;
        assert_eq!(app.library, before.library);
        files.verify(&before)?;
        rename(&mut app)?;
        app.library.macros[0].steps.clear();
        assert!(app.confirm_workspace_review(true).is_err());
        files.verify(&before)?;
        app.library = before.library.clone();
        rename(&mut app)?;
        app.confirm_workspace_review(true)?;
        app.complete_workspace_save()?;
        let saved: Library = serde_json::from_slice(&fs::read(&files.library)?)?;
        assert_eq!(app.library, saved);
        assert_eq!(app.seq, saved.macros[0]);
        assert!(!app.dirty());
        assert_eq!(saved.macros[0].steps, [switch(model, "Office", 2)]);
        assert_eq!(saved.macros[1..], before.library.macros[1..]);
        assert!(playback::check("Nested", &saved.macros, revision, &[]).is_err());
        let reviewed = playback::revision("Nested", &saved.macros)?;
        playback::check("Nested", &saved.macros, reviewed, &[])?;
        assert!(script.next_request().is_none());
    }
    Ok(())
}

#[test]
fn local_switch_references_need_a_fresh_approval_after_reviewed_profile_changes() -> Result<()> {
    use crate::{
        bindings::{
            Sequence, Step,
            switch::{Action, Local},
        },
        ui::profiles::names::Action::Rename,
    };
    for new in [Some("Office"), None] {
        let dir = tempfile::tempdir()?;
        let files = files(&dir);
        let mut before = linked(&dir)?;
        let group = Group::Catalog(NAGA_V2);
        let local = Local {
            model: NAGA_V2,
            name: "Work".into(),
            program: [1; 32],
            approval: [2; 32],
            scene: None,
        };
        let other = Local {
            model: WIRED,
            ..local.clone()
        };
        let step = |local: &Local| Step::Switch(Box::new(Action::Local(Box::new(local.clone()))));
        before.library.macros = vec![
            Sequence {
                name: "Both".into(),
                steps: vec![step(&local), step(&other)],
            },
            Sequence {
                name: "Call".into(),
                steps: vec![Step::Macro("Both".into())],
            },
        ];
        before.desktop.global = serde_json::from_value(serde_json::json!([
            {"chord":{"usage":65,"mods":0},"enabled":true,"action":{"Local":local}},
            {"chord":{"usage":66,"mods":0},"enabled":false,"action":{"Local":other}}
        ]))?;
        // Exercise a resolution change without registering any desktop key.
        seed(&files, &before);
        let (mut app, script) = App::scripted(&Context::default());
        app.library = before.library.clone();
        app.test_desktop(&dir);
        let change = |app: &mut App| -> Result<()> {
            if let Some(new) = new {
                app.save_profile_name(group, Rename, "Work", new, None)
            } else {
                let mut next = app.library.clone();
                assert!(next.remove_product_profile(NAGA_V2, "Work"));
                app.save_profile_links(next, group, "Work", None, true)
            }
        };
        change(&mut app)?;
        assert!(app.import_modal() && !app.writing_import());
        app.confirm_workspace_review(false)?;
        files.verify(&before)?;
        change(&mut app)?;
        app.confirm_workspace_review(true)?;
        app.complete_workspace_save()?;
        let saved: Library = serde_json::from_slice(&fs::read(&files.library)?)?;
        let desktop = Preferences::read(&files.desktop)?;
        assert_eq!(saved, app.library);
        assert_eq!(desktop.global, before.desktop.global[1..]);
        assert_eq!(desktop.global, app.global_links());
        assert_eq!(
            saved.macros[0].steps,
            [Step::Switch(Box::new(local.unapproved(new))), step(&other)]
        );
        assert_eq!(saved.macros[1], before.library.macros[1]);
        assert!(script.next_request().is_none());
    }
    Ok(())
}

#[test]
fn interruption_resolves_against_exact_bytes_and_prevents_standalone_writes() -> Result<()> {
    for at in [Boundary::Prepared, Boundary::Library, Boundary::Desktop] {
        let dir = tempfile::tempdir()?;
        let files = files(&dir);
        let (before, after) = change();
        seed(&files, &before);
        let current = files.verify(&before)?;
        let result = files.replace(current, &before, &after, |step| {
            ensure!(step != at, "interrupted");
            Ok(())
        });
        assert_eq!(result.unwrap_err().to_string(), "interrupted");
        assert!(pending_workspace(&files.desktop).exists());
        assert!(crate::storage::lock_workspace_file(&files.library).is_err());
        assert!(crate::storage::lock_workspace_file(&files.desktop).is_err());
        let expected = if at == Boundary::Prepared {
            &before
        } else {
            &after
        };
        assert!(Preferences::read(&files.desktop)? == expected.desktop);
        files.verify(expected)?;
        assert!(!pending_workspace(&files.desktop).exists());
        recover(&files.desktop)?;
    }
    Ok(())
}

#[test]
fn either_lock_and_competing_game_edits_stop_the_entire_operation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let files = files(&dir);
    let (before, after) = change();
    seed(&files, &before);
    let save = || files.save(default_route().model, &before, &after, |_| Ok(()));
    for file in [&files.library, &files.desktop] {
        let _lock = lock(file)?;
        assert!(save().is_err());
        files.verify(&before)?;
    }
    let mut edited = before.desktop.clone();
    edited.games.get_mut("demo.exe").unwrap().title = "Changed".into();
    edited.save(&files.desktop, &before.desktop)?;
    assert!(save().is_err());
    assert!(Preferences::read(&files.desktop)? == edited);
    assert_eq!(
        serde_json::from_slice::<Library>(&fs::read(&files.library)?)?,
        before.library
    );
    Ok(())
}

#[test]
fn recovery_preserves_a_third_party_edit_between_replacements() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let files = files(&dir);
    let (before, after) = change();
    seed(&files, &before);
    let mut other = before.desktop.clone();
    other.games.clear();
    let edited = serde_json::to_vec_pretty(&other)?;
    let current = files.verify(&before)?;
    assert!(
        files
            .replace(current, &before, &after, |step| {
                if step == Boundary::Library {
                    fs::write(&files.desktop, &edited)?;
                }
                Ok(())
            })
            .is_err()
    );
    assert!(Preferences::read(&files.desktop).is_err());
    assert_eq!(fs::read(&files.desktop)?, edited);
    assert!(pending_workspace(&files.desktop).exists());
    Ok(())
}

fn linked(dir: &tempfile::TempDir) -> Result<Contents> {
    use crate::{
        games::{Game, LocalKeys},
        studio::Output,
    };
    use serde_json::json;
    let (mut before, _) = change();
    let set = before.library.products.get_mut(&NAGA_V2).unwrap();
    set.onboard.insert(2, "Work".into());
    set.stored_slots.insert(2, Slot::named(2, "Stored"));
    let prefs = &mut before.desktop;
    let target = Output::model(NAGA_V2);
    let demo = prefs.games.get_mut("demo.exe").unwrap();
    demo.program = Some(dir.path().join("demo.exe"));
    demo.mouse = Some(LocalKeys {
        model: NAGA_V2,
        profile: "Work".into(),
    });
    demo.keyboard = Some(LocalKeys {
        model: 0x22b,
        profile: "Work".into(),
    });
    demo.local_dpi = true;
    demo.local_approval = Some([8; 32]);
    demo.profile_lighting
        .insert(Output::model(WIRED), "Work".into());
    for (name, direct) in [("named.exe", false), ("direct.exe", true)] {
        let mut game = Game::new_link();
        game.devices.insert(NAGA_V2, Slot::named(2, "Stored"));
        if direct {
            game.direct_slots.insert(NAGA_V2);
        }
        prefs.games.insert(name.into(), game);
    }
    prefs.timelines.insert("Scene".into(), Default::default());
    let content = Startup::fingerprint(
        target,
        &crate::studio::Program::Layers(prefs.timelines["Scene"].clone()),
    )
    .unwrap();
    prefs.startup_lighting.insert(
        target,
        serde_json::from_value(json!({
            "name":"Scene", "endpoint":"fixture", "profile":"Work", "local":true,"slot":null, "content":content
        }))?,
    );
    prefs.media_rows.insert(NAGA_V2, ["Work".into()].into());
    prefs.active_profiles.insert(
        "unit".into(),
        serde_json::from_value(json!({
            "model":NAGA_V2, "name":"Work", "source":"Playback"
        }))?,
    );
    prefs.device_restore.insert(
        "unit".into(),
        crate::catalog::restore::Device {
            pid: NAGA_V2,
            profiles: [("Work".into(), Default::default())].into(),
            shared: None,
        },
    );
    prefs.local_playback.insert(
        NAGA_V2,
        serde_json::from_value(json!({
            "buttons":{"Work":{"Button4":vec![5u8;32]}}, "paused": false
        }))?,
    );
    Ok(before)
}

#[test]
fn rename_and_delete_commit_all_saved_references_without_granting_matching_replacements()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let files = files(&dir);
    let before = linked(&dir)?;
    seed(&files, &before);
    let (mut app, script) = App::scripted(&Context::default());
    app.library = before.library;
    app.test_desktop(&dir);
    let group = Group::Catalog(NAGA_V2);
    let target = crate::studio::Output::model(NAGA_V2);
    let profile = crate::ui::profiles::names::Action::Rename;
    app.save_profile_name(group, profile, "Work", "Office", None)?;
    assert!(app.writing_import());
    assert_eq!(app.library.products[&NAGA_V2].selected, "Work");
    app.complete_workspace_save()?;
    assert_eq!(app.library.products[&NAGA_V2].selected, "Office");
    let prefs = Preferences::read(&files.desktop)?;
    assert_eq!(prefs.games["demo.exe"].profile_lighting[&target], "Office");
    assert_eq!(
        prefs.games["demo.exe"].mouse.as_ref().unwrap().profile,
        "Office"
    );
    assert!(prefs.games["demo.exe"].local_approval.is_none());
    assert_eq!(prefs.local_playback[&NAGA_V2].selection(), Some("Office"));
    assert_eq!(
        prefs.startup_lighting[&target].scope.profile.as_deref(),
        Some("Office")
    );
    assert!(prefs.media_rows[&NAGA_V2].contains("Office"));
    assert!(prefs.device_restore["unit"].profiles.contains_key("Office"));
    assert_eq!(
        serde_json::to_value(&prefs.active_profiles)?["unit"]["name"],
        "Office"
    );
    assert_eq!(prefs.games["named.exe"].devices[&NAGA_V2].label, "Stored");
    let mut next = app.library.clone();
    assert!(next.remove_product_profile(NAGA_V2, "Office"));
    app.save_profile_links(next, group, "Office", None, true)?;
    app.complete_workspace_save()?;
    app.test_desktop(&dir);
    let prefs = &app.desk.prefs.data;
    assert!(prefs.games["named.exe"].devices.is_empty());
    assert!(prefs.games["direct.exe"].devices.contains_key(&NAGA_V2));
    let demo = &prefs.games["demo.exe"];
    assert!(demo.mouse.is_none() && !demo.local_dpi);
    assert_eq!(demo.keyboard.as_ref().unwrap().profile, "Work");
    assert!(!demo.profile_lighting.contains_key(&target));
    assert_eq!(
        demo.profile_lighting[&crate::studio::Output::model(WIRED)],
        "Work"
    );
    assert!(prefs.media_rows.is_empty() && prefs.local_playback.is_empty());
    assert!(prefs.startup_lighting.is_empty() && prefs.active_profiles.is_empty());
    assert!(prefs.device_restore.is_empty());
    let set = app.library.products.get_mut(&NAGA_V2).unwrap();
    set.entries.insert("Office".into(), Default::default());
    set.selected = "Office".into();
    assert!(app.local_approvals().is_empty());
    assert!(script.next_request().is_none());
    Ok(())
}

#[test]
fn dormant_local_shortcuts_reserve_restore_names_and_repair_detaches_only_affected_ones()
-> Result<()> {
    use crate::{bindings::switch::Local, profile_file::backup};
    let dir = tempfile::tempdir()?;
    let files = files(&dir);
    let (mut before, mut after) = change();
    before.desktop.games.clear();
    after.desktop.games.clear();
    let link = |usage, enabled, model, name: &str| {
        let local = Local {
            model,
            name: name.into(),
            program: [1; 32],
            approval: [2; 32],
            scene: None,
        };
        serde_json::json!({
            "chord":{"usage":usage,"mods":0}, "enabled":enabled, "action":{"Local":local}
        })
    };
    before.desktop.global = serde_json::from_value(serde_json::json!([
        link(65, true, NAGA_V2, "Work"),
        link(66, false, NAGA_V2, "Work"),
        link(67, true, WIRED, "Work"),
        link(68, false, NAGA_V2, "Other")
    ]))?;
    after.desktop.global = before.desktop.global[2..].to_vec();
    seed(&files, &before);
    let current = files.verify(&before)?;
    assert!(
        files
            .replace(current, &before, &after, |step| {
                ensure!(step != Boundary::Library, "interrupted");
                Ok(())
            })
            .is_err()
    );
    let mut independent = before.desktop.clone();
    independent.hide_notices = !independent.hide_notices;
    fs::write(&files.desktop, serde_json::to_vec_pretty(&independent)?)?;
    WorkspaceRepair::read(&files.desktop)?.commit()?;
    let repaired = Preferences::read(&files.desktop)?;
    assert_eq!(repaired.global, after.desktop.global);
    assert_eq!(repaired.hide_notices, independent.hide_notices);

    // A legacy library can also lack the target of a disabled shortcut.
    // Adding a backup must not make it usable when the key is re-enabled.
    independent.global.remove(0);
    let dormant = Contents {
        library: after.library,
        desktop: independent,
    };
    let archive =
        backup::prepare(before.library, BTreeMap::new(), BTreeMap::new())?.write(dir.path())?;
    let review = backup::review_cancellable(&archive, &backup::Names::default(), || false)?;
    let merged = dormant.with_destination(|d| review.merge(d, || false))?;
    let names = &merged.library.products[&NAGA_V2].entries;
    assert!(!names.contains_key("Work") && names.contains_key("Work (2)"));
    Ok(())
}

#[test]
fn naga_catalog_and_dedicated_profiles_with_the_same_name_keep_distinct_links() -> Result<()> {
    use crate::{
        bindings::switch::Local,
        ui::{profiles::names::Action::Rename, switching::NAGA_BLE},
    };
    let catalog = Group::Catalog(WIRED);
    let dedicated = Group::Dedicated(Target::Mouse);
    assert_eq!(profile_group(NAGA_BLE), catalog);
    assert_eq!(profile_group(WIRED), dedicated);
    for group in [catalog, dedicated] {
        let dir = tempfile::tempdir()?;
        let paths = files(&dir);
        let mut before = Contents {
            library: Library::default(),
            desktop: Preferences::default(),
        };
        before.library.profiles.push(Profile {
            name: "Work".into(),
            ..Default::default()
        });
        before
            .library
            .products
            .entry(WIRED)
            .or_default()
            .entries
            .insert("Work".into(), Default::default());
        let local = Local {
            model: WIRED,
            name: "Work".into(),
            program: [1; 32],
            approval: [2; 32],
            scene: None,
        };
        before.desktop.global = serde_json::from_value(serde_json::json!([
            {"chord":{"usage":65,"mods":0},"enabled":false,"action":{"Local":local}}
        ]))?;
        let game = before.desktop.games.entry("demo.exe".into()).or_default();
        game.mouse = Some(crate::games::LocalKeys {
            model: WIRED,
            profile: "Work".into(),
        });
        game.program = Some(dir.path().join("demo.exe"));
        before.with_destination(|d| {
            assert!((d.profile_linked)(WIRED, "Work"));
            assert!(!(d.profile_linked)(NAGA_BLE, "Work"));
            Ok(())
        })?;
        let bluetooth = Local {
            model: NAGA_BLE,
            ..local
        };
        before
            .desktop
            .global
            .push(serde_json::from_value(serde_json::json!({
                "chord":{"usage":66,"mods":0},"enabled":false,"action":{"Local":bluetooth}
            }))?);
        let game = before.desktop.games.entry("second.exe".into()).or_default();
        game.mouse = Some(crate::games::LocalKeys {
            model: NAGA_BLE,
            profile: "Work".into(),
        });
        game.program = Some(dir.path().join("second.exe"));
        before.with_destination(|d| {
            assert!((d.profile_linked)(NAGA_BLE, "Work"));
            Ok(())
        })?;
        let key = |pid| format!("unit-{pid:04x}");
        for pid in [WIRED, DONGLE, DOCK, NAGA_BLE] {
            before.desktop.active_profiles.insert(
                key(pid),
                serde_json::from_value(serde_json::json!({
                    "model":WIRED, "name":"Work", "source":{"Stored":Slot::named(2, "Stored")}
                }))?,
            );
        }
        seed(&paths, &before);
        let (mut app, script) = App::scripted(&Context::default());
        app.library = before.library.clone();
        app.test_desktop(&dir);
        app.switching.local = [(WIRED, "Work".into()), (NAGA_BLE, "Work".into())].into();
        app.save_profile_name(group, Rename, "Work", "Office", None)?;
        app.confirm_workspace_review(true)?;
        app.complete_workspace_save()?;
        let saved = Preferences::read(&paths.desktop)?;
        let expected = |pid| {
            if (pid == NAGA_BLE) == (group == catalog) {
                "Office"
            } else {
                "Work"
            }
        };
        assert_eq!(
            saved.games["demo.exe"].mouse.as_ref().unwrap().profile,
            expected(WIRED)
        );
        assert_eq!(
            saved.games["second.exe"].mouse.as_ref().unwrap().profile,
            expected(NAGA_BLE)
        );
        let unaffected = if group == catalog { WIRED } else { NAGA_BLE };
        assert_eq!(saved.global.len(), 1);
        assert!(saved.global[0].targets_local_profile(unaffected, "Work"));
        for pid in [WIRED, DONGLE, DOCK, NAGA_BLE] {
            assert_eq!(
                serde_json::to_value(&saved.active_profiles)?[key(pid)]["name"],
                expected(pid)
            );
        }
        for pid in [WIRED, NAGA_BLE] {
            assert_eq!(app.switching.local[&pid], expected(pid));
        }

        // Even if the other editor kept the old name, an interrupted rename
        // must detach only the original owner's references.
        let interrupted = tempfile::tempdir()?;
        let paths = files(&interrupted);
        seed(&paths, &before);
        let after = Contents {
            library: app.library,
            desktop: saved,
        };
        assert!(
            paths
                .replace(paths.verify(&before)?, &before, &after, |step| {
                    ensure!(step != Boundary::Library, "interrupted");
                    Ok(())
                })
                .is_err()
        );
        let mut other = before.desktop.clone();
        other.hide_notices = !other.hide_notices;
        fs::write(&paths.desktop, serde_json::to_vec_pretty(&other)?)?;
        WorkspaceRepair::read(&paths.desktop)?.commit()?;
        let repaired = Preferences::read(&paths.desktop)?;
        assert_eq!(repaired.global.len(), 1);
        assert!(repaired.global[0].targets_local_profile(unaffected, "Work"));
        assert_eq!(repaired.games["demo.exe"].mouse.is_some(), group == catalog);
        assert_eq!(
            repaired.games["second.exe"].mouse.is_some(),
            group == dedicated
        );
        for pid in [WIRED, DONGLE, DOCK, NAGA_BLE] {
            assert_eq!(
                repaired.active_profiles.contains_key(&key(pid)),
                expected(pid) == "Work"
            );
        }
        assert!(script.next_request().is_none());
    }
    Ok(())
}

#[test]
fn repair_keeps_unrelated_edits_and_checks_every_file_again_after_review() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let files = files(&dir);
    let before = linked(&dir)?;
    seed(&files, &before);
    let mut library = before.library.clone();
    library
        .products
        .get_mut(&NAGA_V2)
        .unwrap()
        .copy_active("Office".into(), true);
    let mut desktop = before.desktop.clone();
    desktop.follow_profile(&before, Group::Catalog(NAGA_V2), "Work", Some("Office"));
    let after = Contents { library, desktop };
    let current = files.verify(&before)?;
    assert!(
        files
            .replace(current, &before, &after, |step| {
                ensure!(step != Boundary::Library, "interrupted");
                Ok(())
            })
            .is_err()
    );
    let mut other = before.desktop.clone();
    other.games.get_mut("demo.exe").unwrap().title = "Changed".into();
    fs::write(&files.desktop, serde_json::to_vec_pretty(&other)?)?;
    let mut app = App::workspace(&Context::default());
    app.test_desktop(&dir);
    assert!(app.devices.desktop_unavailable && app.desk.prefs.interrupted);
    assert!(app.game_links().is_empty() && app.local_approvals().is_empty());
    let plan = WorkspaceRepair::read(&files.desktop)?;
    other.hide_notices = !other.hide_notices;
    let current = serde_json::to_vec_pretty(&other)?;
    fs::write(&files.desktop, &current)?;
    assert!(plan.commit().is_err());
    assert_eq!(fs::read(&files.desktop)?, current);
    let backup = WorkspaceRepair::read(&files.desktop)?.commit()?;
    assert_eq!(fs::read(backup.join("desktop.json"))?, current);
    assert_eq!(
        fs::read(backup.join("library.json"))?,
        fs::read(&files.library)?
    );
    assert!(pending_workspace(&backup.join("desktop.json")).is_file());
    assert!(!pending_workspace(&files.desktop).exists());
    app.test_desktop(&dir);
    assert!(!app.devices.desktop_unavailable && !app.desk.prefs.interrupted);
    let repaired = &app.desk.prefs.data;
    let demo = &repaired.games["demo.exe"];
    assert_eq!(demo.title, "Changed");
    assert_eq!(repaired.hide_notices, other.hide_notices);
    assert!(demo.mouse.is_none() && !demo.local_dpi && demo.local_approval.is_none());
    assert!(demo.keyboard.is_some());
    assert!(repaired.games["named.exe"].devices.is_empty());
    assert!(repaired.games["direct.exe"].devices.contains_key(&NAGA_V2));
    assert!(repaired.startup_lighting.is_empty() && repaired.local_playback.is_empty());
    Ok(())
}

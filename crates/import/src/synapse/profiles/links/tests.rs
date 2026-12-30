//! Profile IDs and input locations are deliberately independent of labels.
use super::*;
use crate::profile_file::{File, Options};
use base64::prelude::*;
use fixtures::{doc, example};
use serde_json::json;

const BLE: u16 = 0x00e9;

fn row(guid: &str) -> Value {
    json!({"inputID":"ScrollButton","outputType":"profileNavigationGroup",
        "profileNavigationGroup":{"profileNavigationAssignment":"Specific","guid":guid,"lightpacId":"blue-theme"}})
}

fn profile(id: &str, name: &str, action: Value) -> Value {
    let mut data = example();
    data["guid"] = json!(id);
    data["name"] = json!(name);
    data["sidePanelMappings"] = json!({});
    data["mappings"] = json!([action,{"inputID":"HPAD_NUM_3","inputType":"KeyInput",
        "keyInput":{"pageID":7,"HID":32},"outputType":"disableGroup"}]);
    data
}

fn envelope(data: Value) -> Result<Value> {
    let payload = BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(&data)?);
    let hash = format!(
        "{:x}",
        md5::compute(serde_json_canonicalizer::to_vec(&data)?)
    );
    Ok(json!({"name":data["name"],"payload":payload,"hash":hash}))
}

fn import(model: u16, lib: &Library, select_target: bool) -> Result<(Library, String)> {
    let mut slot = row("destination");
    slot["profileNavigationGroup"]["profileId"] = json!(3);
    // Reference precedes its destination, with an identical local label.
    let entries = [
        envelope(profile("source", "Shared", row("destination")))?,
        envelope(profile("slot", "By slot", slot))?,
        envelope(profile(
            "destination",
            "Shared",
            json!({"inputID":"ScrollButton","outputType":"profileNavigationGroup",
            "profileNavigationGroup":{"profileNavigationAssignment":"CycleUp"}}),
        ))?,
    ];
    let mut opts = Options::default();
    let package = package::Package::open(
        &serde_json::to_vec(&json!({"productId":model,"profiles":entries}))?,
        &mut opts,
    )?;
    opts.rows[2].select(select_target);
    package.merge(&opts, lib, &Default::default())
}

#[test]
fn host_switches_survive_package_round_trips_without_inventing_a_slot_or_approval() -> Result<()> {
    for model in [WIRED, NAGA_V2, BLE] {
        let (lib, notes) = import(model, &Library::default(), true)?;
        assert!(
            notes.contains("Review the imported profile switch"),
            "{notes}"
        );
        lib.validate(route(WIRED).model)?;
        let hints = &lib.pending_switches;
        assert_eq!(hints.len(), 1);
        let hint = &hints[0];
        assert_eq!(hint.source.name, "Shared");
        assert_eq!(hint.source.model, model);
        assert_eq!(hint.target.model, model);
        assert_eq!(hint.target.id, "destination");
        assert_eq!(hint.target.lighting.as_deref(), Some("blue-theme"));
        assert_eq!(
            hint.suggestion,
            Some(Local {
                model,
                name: "Shared (2)".into()
            })
        );
        assert!(hint.vacant(&lib));
        assert!(lib.onboard.is_empty() && lib.macros.is_empty());
        if model == WIRED {
            assert_eq!(lib.profiles.len(), 3);
            assert_eq!(hint.button, Button::Mouse(3));
            assert_eq!(lib.profiles[0].maps[&82].kind, ActionKind::Disabled);
            assert!(!lib.profiles[0].maps.contains_key(&3));
            assert_eq!(lib.profiles[1].maps[&3].kind, ActionKind::ProfileSlot);
            assert_eq!(lib.profiles[1].maps[&3].value, 3);
        } else {
            let storage = Product::catalog_model(model).unwrap();
            let entries = &lib.products[&storage].entries;
            assert_eq!(entries["Shared"][0].len(), 1);
            let Button::Catalog {
                input,
                shift: false,
            } = &hint.button
            else {
                panic!("wrong layer")
            };
            assert_eq!(
                entries["By slot"][0][input].binding.kind,
                ActionKind::ProfileSlot
            );
            assert_eq!(entries["By slot"][0][input].binding.value, 3);
            assert_eq!(
                entries["Shared (2)"][0][input].binding.kind,
                ActionKind::Profile
            );
        }
        let saved = serde_json::to_vec(&lib)?;
        let copy: Library = serde_json::from_slice(&saved)?;
        assert_eq!(lib, copy);
        assert_eq!(lib, import(model, &lib, true)?.0);
        let (missing, notes) = import(model, &Library::default(), false)?;
        assert!(missing.pending_switches[0].suggestion.is_none());
        assert!(notes.contains("Missing or ambiguous"));
        // Portable files contain controls, never private unresolved IDs.
        let dir = tempfile::tempdir()?;
        let share = File::library(&lib, model)?;
        assert!(
            share
                .options
                .warnings
                .iter()
                .any(|s| s.contains("Pending profile switches"))
        );
        let path = share.export(dir.path())?;
        assert!(!std::fs::read_to_string(&path)?.contains("blue-theme"));
        let restored = File::open(&path, None)?
            .merge(&Library::default(), route(WIRED).model)?
            .0;
        assert!(restored.pending_switches.is_empty());
    }
    Ok(())
}

fn folder(scope: &str, model: u16, records: Vec<Value>) -> Vec<Value> {
    let path = format!("/{scope}/devices/{model}/profiles/");
    let mut files = vec![];
    let mut ids = json!({});
    for data in records {
        let id = data["guid"].as_str().unwrap();
        ids[id] = json!(true);
        files.push(doc(&format!("{path}{id}"), data));
    }
    files.push(json!({"path":path,"common":{"itemsMap":ids}}));
    files
}

#[test]
fn literal_numbered_profiles_keep_their_own_targets_across_repeated_shares_and_snapshots()
-> Result<()> {
    let disable = || json!({"inputID":"ScrollButton","outputType":"disableGroup"});
    for model in [WIRED, NAGA_V2, BLE] {
        for installed in [false, true] {
            let load = |lib: &Library, rows: Vec<Value>| -> Result<Library> {
                if installed {
                    return Ok(fixtures::convert(lib, &folder("owner", model, rows), &[])?.0);
                }
                let entries = rows.into_iter().map(envelope).collect::<Result<Vec<_>>>()?;
                let mut opts = Options::default();
                let package = package::Package::open(
                    &serde_json::to_vec(&json!({"productId":model,"profiles":entries}))?,
                    &mut opts,
                )?;
                Ok(package.merge(&opts, lib, &Default::default())?.0)
            };
            let saved = load(
                &Library::default(),
                vec![profile("old", "Desk", row("old"))],
            )?;
            let incoming = vec![
                profile("a", "Desk", disable()),
                profile("b", "Desk (2)", disable()),
                profile("first", "First", row("a")),
                profile("second", "Second", row("b")),
            ];
            for reversed in [false, true] {
                let mut rows = incoming.clone();
                if reversed {
                    rows.reverse();
                }
                let after = load(&saved, rows.clone())?;
                assert_eq!(after.pending_switches[0], saved.pending_switches[0]);
                assert_eq!(after.pending_switches.len(), 3);
                for (id, name) in [("a", "Desk (3)"), ("b", "Desk (2)")] {
                    let hint = after
                        .pending_switches
                        .iter()
                        .find(|h| h.target.id == id)
                        .unwrap();
                    let target = hint.suggestion.as_ref().unwrap();
                    assert_eq!(
                        target.name, name,
                        "{model:04X}, installed={installed}, reversed={reversed}"
                    );
                    assert!(target.exists(&after));
                }
                assert_eq!(load(&after, rows)?, after);
            }
        }
    }
    Ok(())
}

#[test]
fn long_and_hardware_reserved_labels_remain_distinct_and_exportable() -> Result<()> {
    let first = format!("{}A", "é".repeat(255));
    let second = format!("{}B", "é".repeat(255));
    for model in [WIRED, NAGA_V2] {
        let load = |lib: &Library, rows| {
            fixtures::convert(lib, &folder("owner", model, rows), &[]).map(|(lib, _)| lib)
        };
        let saved = load(
            &Library::default(),
            vec![
                profile("old-a", &first, row("old-a")),
                profile("old-b", &second, row("old-b")),
            ],
        )?;
        let disable = || json!({"inputID":"ScrollButton","outputType":"disableGroup"});
        let mut incoming = vec![
            profile("a", &first, disable()),
            profile("b", &second, disable()),
        ];
        let mut expected = vec![
            crate::profile_file::numbered(&first, 2),
            crate::profile_file::numbered(&second, 3),
        ];
        if model == WIRED {
            incoming.extend([
                profile("c", "On mouse", disable()),
                profile("d", "On mouse (imported)", disable()),
            ]);
            expected.extend([
                "On mouse (imported) (2)".into(),
                "On mouse (imported)".into(),
            ]);
        }
        let imported = load(&saved, incoming.clone())?;
        assert_eq!(load(&imported, incoming)?, imported);
        let dir = tempfile::tempdir()?;
        let path = File::library(&imported, model)?.export(dir.path())?;
        let file = File::open(&path, Some(model))?;
        for name in expected {
            assert!(file.options.rows.iter().any(|row| row.name == name));
        }
    }
    Ok(())
}

#[test]
fn explicit_bluetooth_share_files_open_only_in_their_own_editor() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("profile.synapse4");
    let payload = envelope(profile("source", "Desk", row("source")))?;
    let write = |pid| -> Result<()> {
        std::fs::write(
            &path,
            serde_json::to_vec(&json!({"productId":pid,"profiles":[payload]}))?,
        )?;
        Ok(())
    };
    write(BLE)?;
    for pid in [WIRED, DONGLE] {
        assert!(File::open(&path, Some(pid)).is_err());
    }
    let file = File::open(&path, Some(BLE))?;
    assert_eq!(file.editor(), BLE);
    assert_eq!(file.options.model, WIRED);
    let (lib, report) = file.merge(&Library::default(), route(WIRED).model)?;
    assert!(lib.profiles.is_empty());
    assert_eq!(lib.pending_switches.len(), 1);
    let hint = &lib.pending_switches[0];
    assert_eq!(hint.source.model, BLE);
    assert_eq!(hint.target.model, BLE);
    assert_eq!(hint.suggestion.as_ref(), Some(&hint.source));
    assert!(matches!(hint.button, Button::Catalog { .. }));
    assert!(hint.vacant(&lib));
    assert_eq!(lib.products[&WIRED].entries["Desk"][0].len(), 1);
    assert!(report.contains("Profile · Desk"));
    for pid in [WIRED, DONGLE] {
        write(pid)?;
        assert!(File::open(&path, Some(BLE)).is_err());
        let file = File::open(&path, Some(WIRED))?;
        assert_eq!(file.editor(), WIRED);
        let (both, _) = file.merge(&lib, route(WIRED).model)?;
        assert_eq!(both.products, lib.products);
        assert_eq!(both.profiles[0].name, "Desk");
        assert_eq!(both.pending_switches.len(), 2);
        assert_eq!(both.pending_switches[0], *hint);
        let usb = &both.pending_switches[1];
        assert_eq!(usb.source.model, WIRED);
        assert_eq!(usb.target.model, WIRED);
        assert_eq!(usb.suggestion.as_ref(), Some(&usb.source));
        assert_eq!(usb.button, Button::Mouse(3));
    }
    Ok(())
}

#[test]
fn bluetooth_offline_assignments_do_not_claim_a_dedicated_switch() -> Result<()> {
    let docs = folder(
        "account",
        WIRED,
        vec![profile("source", "Shared", row("source"))],
    );
    let (dedicated, _) = fixtures::convert(&Library::default(), &docs, &[])?;
    assert_eq!(dedicated.pending_switches.len(), 1);
    let mut snapshot = fixtures::installed(docs, vec![], vec![]);
    let mut read =
        |lib: &Library| snapshot.preview(None, lib, Some(BLE), true, false, &Default::default());
    let (both, notes) = read(&dedicated)?;
    assert!(
        notes.contains("Review the imported profile switch"),
        "{notes}"
    );
    assert_eq!(both.profiles, dedicated.profiles);
    assert_eq!(both.pending_switches.len(), 2);
    assert_eq!(both.pending_switches[0], dedicated.pending_switches[0]);
    let hint = &both.pending_switches[1];
    assert_eq!(hint.source.model, BLE);
    assert_eq!(hint.target.model, BLE);
    assert_eq!(hint.suggestion.as_ref(), Some(&hint.source));
    assert!(hint.vacant(&both));
    assert_eq!(both.products[&WIRED].entries["Shared"][0].len(), 1);
    assert_eq!(read(&both)?.0, both);
    assert_eq!(snapshot.installed.rows().next().unwrap().0, BLE);
    assert_eq!(snapshot.fields.profiles[0].model, BLE);
    Ok(())
}

#[test]
fn installed_bluetooth_and_usb_indices_resolve_their_own_switches_and_choices() -> Result<()> {
    let mut docs = folder("owner", WIRED, vec![profile("same", "USB", row("same"))]);
    let mut ble = folder(
        "owner",
        BLE,
        vec![profile("same", "Bluetooth", row("same"))],
    );
    let index = ble.pop().unwrap();
    docs.extend(ble);
    docs.push(index.clone());
    let mut snapshot = fixtures::installed(docs.clone(), vec![], vec![]);
    let run = |snapshot: &mut Snapshot, pid| {
        snapshot.preview(
            None,
            &Library::default(),
            pid,
            true,
            false,
            &Default::default(),
        )
    };
    let (lib, _) = run(&mut snapshot, None)?;
    assert_eq!(lib.pending_switches.len(), 2);
    assert_eq!(lib.profiles[0].name, "USB");
    assert!(lib.products[&WIRED].entries.contains_key("Bluetooth"));
    for (model, name) in [(WIRED, "USB"), (BLE, "Bluetooth")] {
        let h = lib
            .pending_switches
            .iter()
            .find(|h| h.source.model == model)
            .unwrap();
        assert_eq!(h.source.name, name);
        assert_eq!(h.target.model, model);
        assert_eq!(h.suggestion.as_ref(), Some(&h.source));
    }
    snapshot
        .installed
        .row_mut(WIRED, 0)
        .unwrap()
        .choice
        .select(false);
    let selected = run(&mut snapshot, None)?.0;
    assert!(selected.profiles.is_empty());
    assert_eq!(selected.pending_switches.len(), 1);
    assert_eq!(selected.pending_switches[0].source.model, BLE);
    assert_eq!(
        run(
            &mut fixtures::installed(docs.clone(), vec![], vec![]),
            Some(BLE)
        )?
        .0,
        selected
    );

    // Selecting one copy of a duplicated index cannot make a conflicting
    // reference unique, or let USB supply the missing suggestion.
    docs.push(index);
    let mut duplicate = fixtures::installed(docs.clone(), vec![], vec![]);
    run(&mut duplicate, Some(BLE))?;
    duplicate
        .installed
        .row_mut(BLE, 0)
        .unwrap()
        .choice
        .select(false);
    let (ambiguous, notes) = run(&mut duplicate, Some(BLE))?;
    assert_eq!(ambiguous.pending_switches.len(), 1);
    assert!(ambiguous.pending_switches[0].suggestion.is_none());
    assert!(notes.contains("Missing or ambiguous profile switch target"));

    docs.pop();
    docs.last_mut().unwrap()["common"]["itemsMap"] = json!({});
    assert!(
        run(
            &mut fixtures::installed(docs.clone(), vec![], vec![]),
            Some(BLE)
        )
        .is_err()
    );
    // A damaged Bluetooth index can leave live-looking bodies. Do not
    // silently replace those profiles with an unrelated USB record.
    docs.pop();
    let error = run(&mut fixtures::installed(docs, vec![], vec![]), Some(BLE)).unwrap_err();
    assert!(
        error.to_string().contains("missing profile index"),
        "{error}"
    );
    Ok(())
}

#[test]
fn inter_device_switches_resolve_only_within_the_same_account_model_and_selection() -> Result<()> {
    let kb = 0x257;
    let source = json!({"guid":"keyboard","name":"Keys","mappings":[
        {"inputID":"KEY_A","isHyperShift":true,"outputType":"interDeviceGroup",
        "interDeviceGroup":{"interDeviceType":"profileNavigationGroup","deviceContainerId":"private-unit",
            "interPID":DONGLE,"profileNavigationGroup":{"profileNavigationAssignment":"Specific",
                "guid":"device","lightpacId":"red"}}},
        {"inputID":"KEY_B","outputType":"interDeviceGroup","interDeviceGroup":{
            "interDeviceType":"profileNavigationGroup","interPID":"167",
            "profileNavigationGroup":{"profileNavigationAssignment":"Specific","guid":"device"}}},
        {"inputID":"KEY_C","outputType":"interDeviceGroup","interDeviceGroup":{
            "interDeviceType":"profileNavigationGroup","interPID":233,
            "profileNavigationGroup":{"profileNavigationAssignment":"Specific","guid":"device"}}}
    ]});
    let mut docs = folder("selected-owner", kb, vec![source]);
    for (scope, model, name) in [
        ("first-owner", NAGA_V2, "Other"),
        ("first-owner", WIRED, "Also other"),
        ("selected-owner", WIRED, "Right"),
    ] {
        docs.extend(folder(
            scope,
            model,
            vec![profile(
                "device",
                name,
                json!({"inputID":"ScrollButton","outputType":"disableGroup"}),
            )],
        ));
    }
    let mut snapshot = fixtures::installed(docs.clone(), vec![], vec![]);
    let run = |snapshot: &mut Snapshot| {
        snapshot
            .preview(
                None,
                &Library::default(),
                None,
                true,
                false,
                &Default::default(),
            )
            .map(|v| v.0)
    };
    let lib = run(&mut snapshot)?;
    assert_eq!(lib.pending_switches.len(), 3);
    let bluetooth = lib
        .pending_switches
        .iter()
        .find(|h| h.target.model == BLE)
        .unwrap();
    assert_eq!(bluetooth.target.id, "device");
    assert!(bluetooth.suggestion.is_none());
    let first = lib
        .pending_switches
        .iter()
        .find(|h| h.target.model == WIRED)
        .unwrap();
    assert_eq!(
        first.suggestion,
        Some(Local {
            model: WIRED,
            name: "Right".into()
        })
    );
    assert!(matches!(first.button, Button::Catalog { shift: true, .. }));
    assert!(
        lib.pending_switches
            .iter()
            .find(|h| h.target.model == NAGA_V2)
            .unwrap()
            .suggestion
            .is_none()
    );
    let text = serde_json::to_string(&lib)?;
    for secret in ["private-unit", "selected-owner", "first-owner"] {
        assert!(!text.contains(secret));
    }
    snapshot
        .installed
        .row_mut(WIRED, 1)
        .unwrap()
        .choice
        .select(false);
    let lib = run(&mut snapshot)?;
    assert!(lib.pending_switches.iter().all(|h| h.suggestion.is_none()));

    docs.extend(folder(
        "selected-owner",
        BLE,
        vec![profile(
            "device",
            "Right",
            json!({"inputID":"ScrollButton","outputType":"disableGroup"}),
        )],
    ));
    let mut both = fixtures::installed(docs, vec![], vec![]);
    let resolved = run(&mut both)?;
    for model in [BLE, WIRED] {
        let hint = resolved
            .pending_switches
            .iter()
            .find(|h| h.target.model == model)
            .unwrap();
        assert_eq!(
            hint.suggestion,
            Some(Local {
                model,
                name: "Right".into()
            })
        );
    }
    both.installed.row_mut(BLE, 0).unwrap().choice.select(false);
    assert_eq!(
        run(&mut both)?
            .pending_switches
            .iter()
            .filter(|h| h.suggestion.is_some())
            .map(|h| h.target.model)
            .collect::<Vec<_>>(),
        [WIRED]
    );
    Ok(())
}

#[test]
fn identical_sources_in_two_accounts_do_not_share_a_destination_or_retarget_on_reimport()
-> Result<()> {
    for model in [WIRED, NAGA_V2, BLE] {
        let mut docs = vec![];
        for (owner, name) in [("one", "Evening"), ("two", "Morning")] {
            docs.extend(folder(
                owner,
                model,
                vec![
                    profile("a", "Day", row("b")),
                    profile(
                        "b",
                        name,
                        json!({"inputID":"ScrollButton","outputType":"disableGroup"}),
                    ),
                ],
            ));
        }
        let (lib, _) = fixtures::convert(&Library::default(), &docs, &[])?;
        let names: Vec<_> = lib
            .pending_switches
            .iter()
            .map(|h| {
                (
                    h.source.name.as_str(),
                    h.suggestion.as_ref().unwrap().name.as_str(),
                )
            })
            .collect();
        assert_eq!(names, [("Day", "Evening"), ("Day (2)", "Morning")]);
        assert_eq!(fixtures::convert(&lib, &docs, &[])?.0, lib);
        // A later manual remap takes precedence over the imported suggestion.
        let mut lib = lib;
        lib.pending_switches[0].suggestion = Some(Local {
            model,
            name: "Morning".into(),
        });
        assert_eq!(fixtures::convert(&lib, &docs, &[])?.0, lib);
    }
    Ok(())
}

#[test]
fn rejected_dedicated_profile_never_leaks_switches_or_overrides_reserved_inputs() -> Result<()> {
    let mut duplicate = profile("dup", "Repeated", row("target"));
    duplicate["mappings"]
        .as_array_mut()
        .unwrap()
        .push(row("other"));
    let mut primary = profile("click", "Primary", row("target"));
    primary["mappings"][0]["inputID"] = json!("LeftClick");
    let mut unsafe_id = profile("bad", "Unsafe", row("../private"));
    unsafe_id["mappings"][0]["profileNavigationGroup"]["lightpacId"] = json!("C:/private/path");
    let mut plate = profile("plate", "Plate", row("missing"));
    plate["mappings"][0]["inputID"] = json!("KEY_1");
    plate["mappings"][0]["inputType"] = json!("KeyInput");
    let docs = folder("local", WIRED, vec![duplicate, primary, unsafe_id, plate]);
    let (mut lib, notes) = fixtures::convert(&Library::default(), &docs, &[])?;
    assert_eq!(lib.profiles.len(), 2, "{notes}");
    assert_eq!(lib.pending_switches.len(), 1);
    assert_eq!(lib.pending_switches[0].button, Button::Mouse(64));
    lib.retire_switches();
    assert_eq!(lib.pending_switches.len(), 1);
    let p = lib.profiles.iter_mut().find(|p| p.name == "Plate").unwrap();
    p.maps.insert(64, Binding::new(ActionKind::Disabled));
    lib.retire_switches();
    assert!(lib.pending_switches.is_empty());
    Ok(())
}

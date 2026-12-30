//! Read-only preparation for setup, Settings and the CLI. The caller controls whether
//! to persist the returned library, including when some records were skipped.
use super::*;
use crate::catalog::PRODUCTS;
use std::collections::BTreeSet;

pub fn welcome(
    dir: &Path,
    lib: &Library,
    profiles: bool,
    macros: bool,
) -> Result<(Library, String)> {
    ensure!(profiles || macros, "Select profiles or macros to import");
    store::capture(dir, |reader| {
        stage(lib, profiles, macros, |name, warnings| {
            reader.read(name, warnings)
        })
    })
}

pub(super) fn stage(
    lib: &Library,
    profiles: bool,
    macros: bool,
    read: impl FnMut(&str, &mut Vec<String>) -> Result<Vec<Value>>,
) -> Result<(Library, String)> {
    stage_selected(lib, profiles, macros, &Default::default(), None, read)
}

pub(super) fn stage_selected(
    lib: &Library,
    profiles: bool,
    macros: bool,
    choices: &reuse::Choices,
    review: Option<(&mut Installed, &mut FieldReview)>,
    mut read: impl FnMut(&str, &mut Vec<String>) -> Result<Vec<Value>>,
) -> Result<(Library, String)> {
    ensure!(profiles || macros, "Select profiles or macros to import");
    let mut batch = Batch::new(lib, choices);
    (batch.installed, batch.fields) = review.unzip();
    let mut load = |store: &str, category: &str, warnings: &mut Vec<String>| {
        match read(store, warnings) {
            // Setup can still offer the other category for review. A profile-only
            // import must never silently discard bindings when its store fails.
            Err(e) if profiles && macros => {
                warnings.push(format!("Could not read {category} · {e:#}"));
                Ok(Vec::new())
            }
            result => result.with_context(|| format!("Could not read {category}")),
        }
    };
    let docs = if profiles {
        load("nodes", "profiles", &mut batch.warnings)?
    } else {
        Vec::new()
    };
    let (models, unsupported) = catalog_models(&docs, &mut batch.warnings);
    let references = batch
        .installed
        .as_deref()
        .is_none_or(Installed::needs_macros)
        && docs.iter().any(|doc| {
            doc["path"]
                .as_str()
                .and_then(|s| s.rsplit_once("/devices/"))
                .and_then(|(_, s)| s.split_once("/profiles/"))
                .and_then(|(id, _)| id.parse::<u16>().ok())
                .is_some_and(|pid| {
                    pid != stand::MODEL && (matches!(pid, WIRED | DOCK) || models.contains(&pid))
                })
                && doc["common"]["body"]
                    .as_str()
                    .is_some_and(|s| s.contains("macroGroup"))
        });
    let records = if macros || references {
        load("macros", "macros", &mut batch.warnings)?
    } else {
        Vec::new()
    };
    let mut summary = Vec::new();
    let named = if macros {
        let n = named_macros(&mut batch, &records);
        summary.push(format!("{n} named macros recognized"));
        n
    } else {
        0
    };
    if profiles {
        let (mut devices, bindings) = merge_dedicated(&docs, &records, &mut batch)?;
        let mut assignments = 0;
        let mut settings = 0;
        for pid in models {
            let p = &PRODUCTS[&pid];
            let before = batch.accepted;
            let start = batch.warnings.len();
            let counts = merge_buttons(p, &docs, &records, &mut batch)?;
            assignments += counts.imported;
            settings += counts.settings_added + counts.preferences_added;
            for warning in &mut batch.warnings[start..] {
                *warning = format!("{} · {warning}", p.name);
            }
            devices += usize::from(batch.accepted > before);
        }
        batch.links_done()?;
        // Unsupported models never participate in assignment discovery,
        // conflict handling or the list of profiles offered for import.
        if let Some(review) = batch.fields.as_deref_mut() {
            for pid in unsupported {
                for record in records::read(&docs, pid, &mut Vec::new(), &mut batch.intake)? {
                    review.unsupported(pid, &record.data);
                }
            }
        }
        let plural = |count| if count == 1 { "" } else { "s" };
        summary.push(format!(
            "{} profile{} recognized across {devices} device{} · {} new profile{}",
            batch.accepted,
            plural(batch.accepted),
            plural(devices),
            batch.added,
            plural(batch.added)
        ));
        if bindings > 0 {
            summary.push(format!(
                "{bindings} named macro assignment{}",
                plural(bindings)
            ));
        }
        if assignments > 0 {
            summary.push(format!(
                "{assignments} catalog button assignment{}",
                plural(assignments)
            ));
        }
        if settings > 0 {
            summary.push(format!("{settings} new device settings and preferences"));
        }
        if !macros {
            // Only macros resolved by a successfully imported assignment
            // are in the cache. Never import unrelated records here.
            for m in &records {
                if let Some(guid) = m["guid"].as_str()
                    && let Some(local) = batch.names.get(guid)
                    && let Some(original) = m["name"].as_str()
                    && original != local
                {
                    batch.renamed.push(format!("Macro · {original} → {local}"));
                }
            }
            summary.push(format!(
                "{} referenced macros recognized",
                batch.names.len()
            ));
        }
    }
    batch.session.verify()?;
    batch.place_new_macros(lib, macros, |warnings| read("editorProfiles", warnings));
    let notes = records::summary(&batch.warnings);
    ensure!(
        named + batch.accepted > 0
            || batch
                .installed
                .as_ref()
                .is_some_and(|list| !list.is_empty()),
        "No profiles or macros could be imported. Check the selected Synapse 4 database and categories. Nothing was saved.{notes}"
    );
    if macros || references {
        let added = batch.out.macros.len() - lib.macros.len();
        if profiles {
            summary.push(format!("{added} new macros"));
        } else {
            // Keep macro-only counts on one line. The selection preview
            // replaces this summary and keeps the notes that follow.
            summary[0].push_str(&format!(" · {added} new macros"));
        }
    }
    if !batch.renamed.is_empty() {
        summary.push(
            if choices.0.is_empty() {
                "Name conflicts kept separate"
            } else {
                "Imported names and reused macros"
            }
            .into(),
        );
        summary.extend(batch.renamed);
    }
    Ok((batch.out, format!("{}{notes}", summary.join("\n"))))
}

fn named_macros(batch: &mut Batch, records: &[Value]) -> usize {
    // A duplicate GUID may still contain two useful sequences, but picking
    // one for an assignment would silently redirect that button.
    let mut counts = BTreeMap::new();
    for guid in records.iter().filter_map(|m| m["guid"].as_str()) {
        *counts.entry(guid).or_insert(0usize) += 1;
    }
    let mut accepted = 0;
    for (i, record) in records.iter().enumerate() {
        let Some(name) = record["name"].as_str().filter(|s| !s.trim().is_empty()) else {
            batch
                .warnings
                .push(format!("Skipped macro {} · missing name", i + 1));
            continue;
        };
        let imported = match record["guid"].as_str() {
            Some(id) if !id.is_empty() && counts[id] == 1 => resolve_macro(
                id,
                None,
                records,
                &mut batch.names,
                &mut batch.out,
                &mut batch.session,
            ),
            _ => actions::import_macro(
                record,
                None,
                records,
                &mut batch.names,
                &mut batch.out,
                &mut batch.session,
            ),
        };
        match imported {
            Ok(local) => {
                if name != local {
                    batch.renamed.push(format!("Macro · {name} → {local}"));
                }
                accepted += 1;
            }
            Err(e) => batch.warnings.push(format!("Skipped macro {name} · {e:#}")),
        }
    }
    accepted
}

fn catalog_models(docs: &[Value], warnings: &mut Vec<String>) -> (BTreeSet<u16>, BTreeSet<u16>) {
    let mut models = BTreeSet::new();
    let mut unsupported = BTreeSet::new();
    for doc in docs {
        let Some((_, raw)) = doc["path"]
            .as_str()
            .and_then(|s| s.strip_suffix("/profiles/"))
            .and_then(|s| s.rsplit_once("/devices/"))
        else {
            continue;
        };
        if let Some(items) = doc["common"]["itemsMap"].as_object() {
            if items.values().any(|v| !v.is_boolean()) {
                warnings.push(format!(
                    "Device {raw} · skipped malformed profile index entries"
                ));
            }
            if !items.values().any(|v| v == true) {
                continue;
            }
        }
        let Some(pid) = raw.parse::<u16>().ok().filter(|pid| pid.to_string() == raw) else {
            warnings.push(format!("Skipped invalid product ID {raw}"));
            continue;
        };
        if matches!(pid, WIRED | DOCK) {
            continue;
        }
        match PRODUCTS.get(&pid) {
            Some(p) if Product::catalog_model(pid).is_some() && can_import(p) => {
                models.insert(pid);
            }
            Some(p) if p.model != pid => warnings.push(format!(
                "Skipped {} transport index {pid:04X} · expected model {:04X}",
                p.name, p.model
            )),
            other => {
                if other.is_some() {
                    unsupported.insert(pid);
                }
                warnings.push(format!("Skipped unsupported device {pid:04X}"));
            }
        }
    }
    (models, unsupported)
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{doc, example};
    use super::*;
    use serde_json::json;

    fn source(pid: u16, value: Value) -> [Value; 2] {
        let path = format!("/account/devices/{pid}/profiles/");
        [
            json!({"path":path,"common":{"itemsMap":{"id":true,"deleted":false}}}),
            doc(&format!("{path}id"), value),
        ]
    }

    fn sequence(guid: &str, name: &str, ms: u32) -> Value {
        json!({"guid":guid,"name":name,"appEngine":{"events":[{"type":"delay","ms":ms}]}})
    }

    #[test]
    fn profile_only_import_uses_the_catalog_without_a_dedicated_mouse() -> Result<()> {
        let docs = source(
            599,
            json!({"guid":"id","name":"Typing","mappings":[
                {"inputID":"KEY_A","outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_PAGE_UP","modifiers":["SHIFT"]}}
            ]}),
        );
        let read = |store: &str, _: &mut Vec<String>| {
            assert_eq!(store, "nodes");
            Ok(docs.to_vec())
        };
        let (out, report) = stage(&Library::default(), true, false, read)?;
        assert!(out.profiles.is_empty() && out.macros.is_empty());
        assert_eq!(out.products.len(), 1);
        assert_eq!(
            out.products[&599].entries["Typing"][0]["KEY_A"].label(),
            "Shift + Page Up"
        );
        assert!(report.contains("1 profile recognized across 1 device"));
        assert!(!report.contains("Naga") && !report.contains("dock"));
        assert_eq!(stage(&out, true, false, read)?.0, out);
        Ok(())
    }

    #[test]
    fn profile_only_import_stops_if_referenced_macros_cannot_be_read() {
        let err = stage(&Library::default(), true, false, |store, _| {
            if store == "nodes" {
                return Ok(source(599, json!({"guid":"id","name":"Typing","mappings":[
                    {"inputID":"KEY_A","outputType":"macroGroup","macroGroup":{"guid":"g","macroPlaybackOption":"Once"}}
                ]})).to_vec());
            }
            bail!("Source database changed")
        }).unwrap_err();
        assert!(format!("{err:#}").contains("Source database changed"));
    }

    #[test]
    fn nested_guid_dependencies_survive_collisions_in_profiles_only_and_full_imports() -> Result<()>
    {
        use crate::bindings::{Sequence, Step::*};
        let mut lib = Library::default();
        for name in ["Parent", "Target"] {
            lib.merge_one(Sequence {
                name: name.into(),
                steps: vec![Delay(7)],
            });
        }
        let mut docs = Vec::new();
        for pid in [167, WIRED] {
            docs.extend(source(pid, example()));
        }
        let parent = json!({"name":"Parent","guid":"g","appEngine":{"events":[
            {"type":"macro","flag":0,"guid":"target"}
        ]}});
        let child = sequence("target", "Target", 42);
        let unrelated = sequence("extra", "Other", 88);
        for all in [false, true] {
            for reversed in [false, true] {
                let mut rows = vec![parent.clone(), child.clone(), unrelated.clone()];
                if reversed {
                    rows.reverse();
                }
                let mut read = |store: &str, _: &mut Vec<String>| {
                    Ok(if store == "nodes" {
                        docs.clone()
                    } else {
                        rows.clone()
                    })
                };
                let (next, _) = stage(&lib, true, all, &mut read)?;
                assert_eq!(next.macros.len(), 4 + usize::from(all));
                assert_eq!(next.profiles[0].macro_names[&65], "Parent (2)");
                assert_eq!(
                    next.products[&167].entries["First"][0]["side-3-KEY_2"]
                        .name
                        .as_deref(),
                    Some("Parent (2)")
                );
                let saved = next.macros.iter().find(|m| m.name == "Parent (2)").unwrap();
                assert_eq!(saved.steps, [Macro("Target (2)".into())]);
                assert_eq!(saved.playable(&next.macros)?.steps, [Delay(42)]);
                assert_eq!(stage(&next, true, all, &mut read)?.0, next);
            }
        }
        Ok(())
    }

    #[test]
    fn reuse_precedes_nested_guid_and_both_profile_layer_collision_checks() -> Result<()> {
        use crate::bindings::{Sequence, Step::*};
        let before = Library {
            macros: vec![
                Sequence {
                    name: "Leaf".into(),
                    steps: vec![Delay(7)],
                },
                Sequence {
                    name: "Saved".into(),
                    steps: vec![Delay(42)],
                },
            ],
            ..Default::default()
        };
        let mut docs = vec![];
        let mut profile = example();
        let shift = &mut profile["sidePanelMappings"]["12ButtonSide"][1];
        *shift = json!({"inputID":"KEY_1","isHyperShift":true,"outputType":"macroGroup",
                       "macroGroup":{"guid":"child","macroPlaybackOption":"Once"}});
        for pid in [WIRED, 167] {
            docs.extend(source(pid, profile.clone()));
        }
        let records = vec![
            json!({"name":"Parent","guid":"g","appEngine":{"events":[
                {"type":"macro","flag":0,"guid":"child"}
            ]}}),
            sequence("child", "Leaf", 42),
        ];
        let mut snapshot = Snapshot::default();
        for (name, rows) in [
            ("nodes", docs),
            ("macros", records),
            ("editorProfiles", vec![]),
        ] {
            snapshot.stores.insert(
                name.to_owned(),
                Store {
                    rows: Ok(rows),
                    warnings: vec![],
                },
            );
        }
        let choices = reuse::Choices([("Leaf (2)".into(), "Saved".into())].into());
        for (product, all) in [(None, true), (None, false), (Some(167), false)] {
            let mut run = |lib: &Library, policy: &reuse::Choices| {
                snapshot
                    .preview(None, lib, product, true, all, policy)
                    .map(|r| r.0)
            };
            let kept = run(&before, &Default::default())?;
            assert_eq!(kept.macros.len(), 4);
            let rows = reuse::matches(&before, &kept);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].incoming, "Leaf (2)");
            assert_eq!(rows[0].candidates.as_slice(), ["Saved"]);
            let after = run(&before, &choices)?;
            assert_eq!(&after.macros[..2], before.macros);
            assert_eq!(after.macros.len(), 3);
            assert_eq!(after.macros[2].steps, [Macro("Saved".into())]);
            let layers = &after.products[&167].entries["First"];
            assert_eq!(layers[0]["side-3-KEY_2"].name.as_deref(), Some("Parent"));
            assert_eq!(layers[1]["side-3-KEY_1"].name.as_deref(), Some("Saved"));
            if product.is_none() {
                assert_eq!(after.profiles[0].macro_names[&65], "Parent");
                assert_eq!(after.profiles[0].macro_names[&320], "Saved");
            } else {
                assert!(after.profiles.is_empty());
            }
            assert_eq!(run(&after, &choices)?, after);
            assert_eq!(run(&kept, &Default::default())?, kept);
        }
        Ok(())
    }

    #[test]
    fn choosing_one_guid_never_consumes_another_with_the_same_source_name() -> Result<()> {
        use crate::bindings::{Sequence, Step::*};
        let before = Library {
            macros: vec![Sequence {
                name: "Saved".into(),
                steps: vec![Delay(14)],
            }],
            ..Default::default()
        };
        let mut docs = vec![];
        let mut profile = example();
        profile["sidePanelMappings"]["12ButtonSide"][1] = json!({
            "inputID":"KEY_1","isHyperShift":true,"outputType":"macroGroup",
            "macroGroup":{"guid":"other","macroPlaybackOption":"Once"}
        });
        for pid in [WIRED, 167] {
            docs.extend(source(pid, profile.clone()));
        }
        let mut records = vec![sequence("g", "Shared", 14), sequence("other", "Shared", 31)];
        for all in [true, false] {
            for _ in 0..2 {
                records.reverse();
                let run = |lib: &Library, choices: &reuse::Choices| {
                    stage_selected(lib, true, all, choices, None, |store, _| {
                        Ok(match store {
                            "nodes" => docs.clone(),
                            "macros" => records.clone(),
                            _ => vec![],
                        })
                    })
                    .map(|v| v.0)
                };
                let default = run(&before, &Default::default())?;
                let rows = reuse::matches(&before, &default);
                assert_eq!(rows.len(), 1);
                let selected = reuse::Choices([(rows[0].incoming.clone(), "Saved".into())].into());
                let result = run(&before, &selected)?;
                assert_eq!(result.macros.len(), 2);
                assert_eq!(result.macros[1].steps, [Delay(31)]);
                let preserved = &result.macros[1].name;
                assert_eq!(result.profiles[0].macro_names[&65], "Saved");
                assert_eq!(&result.profiles[0].macro_names[&320], preserved);
                let layers = &result.products[&167].entries["First"];
                assert_eq!(layers[0]["side-3-KEY_2"].name.as_deref(), Some("Saved"));
                assert_eq!(layers[1]["side-3-KEY_1"].name.as_ref(), Some(preserved));
                assert_eq!(run(&result, &selected)?, result);
            }
        }
        Ok(())
    }

    #[test]
    fn profile_first_keeps_dates_and_folders_for_only_new_referenced_macros() -> Result<()> {
        let product = &PRODUCTS[&167];
        let docs = source(product.model, example());
        let rows = [
            sequence("g", "Bound", 50),
            sequence("other", "Unrelated", 30),
        ];
        let folder = |id: &str, folder: &str, date: u64| {
            doc(
                "/macro/editorProfiles/id",
                json!({"type":"folder", "name":folder, "date":date,
                "childs":[{"type":"file", "guid":id, "date":date+1}]}),
            )
        };
        let folders = vec![folder("g", "Games", 420), folder("other", "More", 123)];
        let read = |store: &str, _: &mut Vec<String>| {
            Ok(match store {
                "nodes" => docs.to_vec(),
                "macros" => rows.to_vec(),
                "editorProfiles" => folders.clone(),
                _ => panic!("unexpected store"),
            })
        };
        let mut lib = Library::default();
        lib.merge_one(from_engine("Bound", &sequence("old", "Bound", 99), &[])?);
        let (mut first, _) = stage(&lib, true, false, read)?;
        assert_eq!(
            first,
            stage_buttons(
                product,
                &lib,
                &docs,
                &rows,
                Batch::new(&lib, &Default::default()),
                |_| Ok(folders.clone())
            )?
            .0
        );
        assert_eq!(
            first.folders.created,
            BTreeMap::from([("Bound (2)".into(), 421)])
        );
        assert_eq!(first.folders.entries["Bound (2)"], ["Games"]);
        assert_eq!(first.folders.paths.len(), 1);
        assert_eq!(
            first.folders.folder_dates,
            [(vec!["Games".to_owned()], 420)]
        );
        let (all, _) = stage(&first, false, true, read)?;
        assert_eq!(all.folders, stage(&lib, true, true, read)?.0.folders);
        first.folders.entries.remove("Bound (2)");
        first.folders.created.insert("Bound (2)".into(), 3);
        let (again, _) = stage(&first, true, true, read)?;
        assert_eq!(again.folders.created["Bound (2)"], 3);
        assert!(!again.folders.entries.contains_key("Bound (2)"));
        assert_eq!(again.folders.entries["Unrelated"], ["More"]);
        assert_eq!(again.folders.created["Unrelated"], 124);
        Ok(())
    }

    #[test]
    fn nested_cycles_do_not_leave_partial_profile_imports() {
        let mut out = Library::default();
        let mut names = BTreeMap::new();
        let rows = vec![
            json!({"name":"Root","guid":"a","appEngine":{"events":[
                {"type":"macro","flag":0,"guid":"b"},
                {"type":"macro","flag":0,"guid":"c"}
            ]}}),
            sequence("b", "Valid", 10),
            json!({"name":"Circular","guid":"c","appEngine":{"events":[
                {"type":"macro","flag":0,"guid":"a"}
            ]}}),
        ];
        assert!(
            resolve_macro(
                "a",
                None,
                &rows,
                &mut names,
                &mut out,
                &mut Default::default()
            )
            .is_err()
        );
        assert!(out.macros.is_empty());
        assert!(names.is_empty());
    }

    #[test]
    fn first_run_resolves_named_conflicts_once_for_dedicated_and_catalog_profiles() {
        let mut lib = Library::default();
        lib.merge_one(from_engine("Named", &sequence("old", "Named", 10), &[]).unwrap());
        let mut docs = Vec::new();
        for pid in [167, WIRED, DOCK] {
            docs.extend(source(pid, example()));
        }
        docs.extend(source(599, json!({"guid":"id","name":"Typing","mappings":[
            {"inputID":"KEY_A","outputType":"macroGroup","macroGroup":{"guid":"g","macroPlaybackOption":"Once"}}
        ]})));
        let macros = vec![
            sequence("g", "Named", 20),
            sequence("unused", "Not bound", 30),
        ];
        for all in [false, true] {
            let mut reads = Vec::new();
            let mut read = |store: &str, _: &mut Vec<String>| {
                reads.push(store.to_owned());
                Ok(if store == "nodes" {
                    docs.clone()
                } else {
                    macros.clone()
                })
            };
            let (next, report) = stage(&lib, true, all, &mut read).unwrap();
            assert_eq!(lib.macros.len(), 1);
            assert!(lib.profiles.is_empty() && lib.products.is_empty());
            assert_eq!(next.macros.len(), 2 + usize::from(all));
            assert_eq!(next.profiles.len(), 2);
            assert_eq!(next.products.len(), 2);
            assert_eq!(next.profiles[0].macro_names[&65], "Named (2)");
            assert_eq!(
                next.products[&167].entries["First"][0]["side-3-KEY_2"]
                    .name
                    .as_deref(),
                Some("Named (2)")
            );
            assert_eq!(
                next.products[&599].entries["Typing"][0]["KEY_A"]
                    .name
                    .as_deref(),
                Some("Named (2)")
            );
            assert!(report.contains("4 profiles recognized across 4 devices"));
            assert!(report.contains("Named → Named (2)"));
            assert_eq!(stage(&next, true, all, &mut read).unwrap().0, next);
            assert_eq!(
                reads,
                ["nodes", "macros", "editorProfiles", "nodes", "macros"]
            );
        }
    }

    #[test]
    fn macros_only_ignores_missing_profiles_and_reports_unusable_macros() {
        let records = vec![
            sequence("a", "Exact Name", 20),
            sequence("b", "Exact Name", 30),
            json!({"name":"Damaged","appEngine":{"events":[{"type":"unknown"}]}}),
            json!({}),
        ];
        let (out, report) = stage(&Library::default(), false, true, |store, _| {
            if store == "editorProfiles" {
                return Ok(vec![]);
            }
            assert_eq!(store, "macros");
            Ok(records.clone())
        })
        .unwrap();
        assert!(out.products.is_empty() && out.profiles.is_empty());
        assert_eq!(out.macros[0].name, "Exact Name");
        assert_eq!(out.macros[1].name, "Exact Name (2)");
        assert!(report.contains("Skipped macro Damaged"));
        assert!(report.contains("missing name"));
    }

    #[test]
    fn failures_and_unknown_devices_are_visible_without_losing_good_records() {
        let lib = Library::default();
        let mut bad = source(599, json!({"guid":"id","name":"Broken","mappings":false})).to_vec();
        bad.extend(source(65535, example()));
        let err = stage(&lib, true, false, |_, _| Ok(bad.clone()))
            .unwrap_err()
            .to_string();
        assert!(err.contains("Invalid button list") && err.contains("unsupported device FFFF"));
        let mut good = example();
        good["sidePanelMappings"] = Value::Null;
        bad.extend(source(167, good));
        let (out, report) = stage(&lib, true, false, |store, _| {
            assert_eq!(store, "nodes");
            Ok(bad.clone())
        })
        .unwrap();
        assert!(out.products.contains_key(&167));
        assert!(
            report.contains("Invalid button list") && report.contains("unsupported device FFFF")
        );
        let (out, report) = stage(&lib, true, true, |store, _| {
            if store == "nodes" {
                bail!("Damaged nodes")
            }
            Ok(vec![sequence("a", "Kept", 20)])
        })
        .unwrap();
        assert_eq!(out.macros.len(), 1);
        assert!(report.contains("Damaged nodes"));
        assert!(stage(&lib, false, false, |_, _| panic!("must not read")).is_err());
        assert!(stage(&lib, false, true, |_, _| Ok(vec![json!({})])).is_err());
    }

    #[test]
    fn ambiguous_guids_do_not_reassign_buttons_when_importing_all_macros() {
        let (out, report) = stage(&Library::default(), true, true, |store, _| {
            Ok(if store == "nodes" {
                source(WIRED, example()).to_vec()
            } else {
                vec![sequence("g", "One", 10), sequence("g", "Two", 20)]
            })
        })
        .unwrap();
        assert_eq!(out.macros.len(), 2);
        assert!(out.profiles.is_empty() && report.contains("Ambiguous macro GUID"));
    }
}

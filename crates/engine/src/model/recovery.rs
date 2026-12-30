//! Recover readable records without changing the original during inspection.
//! Keep the exact input bytes, including fields this version cannot interpret.
use super::*;
use crate::{
    bindings::{Sequence, Step},
    product::Profiles,
};
use anyhow::Context as _;
use serde_json::{Value, json};
use std::{collections::BTreeSet, io::Write, path::PathBuf};

pub struct Recovery {
    path: PathBuf,
    original: Vec<u8>,
    recovered: Library,
    skipped: Vec<String>,
}

// Work from leaves to callers so an invalid dependency also blocks indirect
// profile references. No recursion or expansion of the user's event stream.
fn recover_links(
    drafts: &mut [Sequence],
    ambiguous: &BTreeSet<&str>,
    report: &mut Vec<String>,
) -> BTreeSet<String> {
    let mut callers = BTreeMap::<&str, Vec<usize>>::new();
    let mut pending = vec![0usize; drafts.len()];
    let mut ready = Vec::new();
    for (i, draft) in drafts.iter().enumerate() {
        for step in &draft.steps {
            match step {
                Step::Macro(name) => callers.entry(name).or_default().push(i),
                // Passive references already require manual selection.
                Step::LegacyMacro(_) => (),
                _ => continue,
            }
            pending[i] += 1;
        }
        if pending[i] == 0 {
            ready.push(i);
        }
    }
    let mut resolved = BTreeSet::new();
    while let Some(i) = ready.pop() {
        let name = &drafts[i].name;
        if ambiguous.contains(name.as_str()) {
            continue;
        }
        resolved.insert(name.clone());
        for &caller in callers.get(name.as_str()).into_iter().flatten() {
            pending[caller] -= 1;
            if pending[caller] == 0 {
                ready.push(caller);
            }
        }
    }

    // Anything still waiting depends on a missing, ambiguous, unverified or
    // circular call. Preserve the row and its label for repair. Never let a
    // later import with the same name re-enable it without a user decision.
    for (draft, count) in drafts.iter_mut().zip(pending) {
        if count == 0 {
            continue;
        }
        for step in &mut draft.steps {
            if let Step::Macro(name) = step
                && !name.is_empty()
                && !resolved.contains(name)
            {
                *step = Step::LegacyMacro(std::mem::take(name));
            }
        }
        report.push(format!(
            "Macro “{}” · {count} unresolved {}. Review the macro rows before playback.",
            draft.name,
            if count == 1 { "call" } else { "calls" }
        ));
    }
    resolved
}

impl Recovery {
    pub fn preview(model: &Model) -> Result<Self> {
        Self::inspect(Library::path(model)?, model)
    }

    fn inspect(path: PathBuf, model: &Model) -> Result<Self> {
        ensure!(
            fs::symlink_metadata(&path)?.is_file(),
            "Select a regular library file"
        );
        let original = fs::read(&path)?;
        ensure!(
            Library::decode(model, Some(&original)).is_err(),
            "The library is readable again. Reopen the app to load it."
        );
        let doc: Value = serde_json::from_slice(&original)
            .context("The file is not complete JSON. Restore a known backup")?;
        let mut skipped = Vec::new();
        let mut recovered = Library::default();

        // Drafts can be unfinished. Do not enforce onboard encoding constraints.
        let mut named = BTreeSet::new();
        let mut ambiguous = BTreeSet::new();
        if let Some(macros) = doc["macros"].as_array() {
            // Even an unreadable draft can share a name with a good one. Never
            // quietly redirect a button assignment if its target is ambiguous.
            let mut seen = BTreeSet::new();
            for (index, raw) in macros.iter().enumerate() {
                if let Some(name) = raw["name"].as_str()
                    && !seen.insert(name)
                {
                    ambiguous.insert(name);
                }
                let Ok(seq) = serde_json::from_value::<Sequence>(raw.clone()) else {
                    skipped.push(format!("Macro {} · invalid data", index + 1));
                    continue;
                };
                if seq.name.trim().is_empty() || seq.name.contains('\0') || seq.name.len() > 99 {
                    skipped.push(format!("Macro {} · invalid name", index + 1));
                } else if let Err(error) = seq.validate_structure() {
                    skipped.push(format!("Macro {} · {error}", index + 1));
                } else if !named.insert(seq.name.clone()) {
                    skipped.push(format!("Macro {} · duplicate name {}", index + 1, seq.name));
                } else {
                    recovered.macros.push(seq);
                }
            }
        } else {
            skipped.push("Invalid macro list".into());
        }
        let linked = recover_links(&mut recovered.macros, &ambiguous, &mut skipped);
        if let Some(raw) = doc.get("folders") {
            match serde_json::from_value::<crate::model::folders::Folders>(raw.clone()) {
                Ok(f) => recovered.folders = f.subset(&recovered.macros),
                Err(_) => skipped.push("Invalid macro folders".into()),
            }
        }
        let resolved = |name: &String| linked.contains(name);

        if let Some(profiles) = doc["profiles"].as_array() {
            for (i, raw) in profiles.iter().enumerate() {
                let label = raw["name"].as_str().unwrap_or("Unnamed");
                match serde_json::from_value::<Profile>(raw.clone()) {
                    Ok(p) if supported_profile(model, &p) && p.local_names().all(resolved) => {
                        recovered.profiles.push(p)
                    }
                    _ => skipped.push(format!(
                        "Profile {} · {label} · invalid settings or macro reference",
                        i + 1
                    )),
                }
            }
        } else {
            skipped.push("Invalid device profile list".into());
        }

        if let Some(slots) = doc["onboard"].as_object() {
            for (id, value) in slots {
                if let (Ok(id @ 1..=5), Some(name)) = (id.parse::<u8>(), value.as_str())
                    && recovered
                        .profiles
                        .iter()
                        .any(|p| p.target == Target::Mouse && p.name == name)
                {
                    recovered.onboard.insert(id, name.to_owned());
                    if let Ok(key) =
                        serde_json::from_value::<Slot>(doc["stored_slots"][id.to_string()].clone())
                        && key.id == id
                    {
                        recovered.stored_slots.insert(id, key);
                    }
                } else {
                    skipped.push(format!("Slot {id} · local profile unavailable"));
                }
            }
        }

        if let Some(selected) = doc["selected"].as_object() {
            for (target, name) in selected {
                if let (Ok(target), Some(name)) = (
                    serde_json::from_value::<Target>(json!(target)),
                    name.as_str(),
                ) && recovered
                    .profiles
                    .iter()
                    .any(|p| p.target == target && p.name == name)
                {
                    recovered.selected.insert(target, name.to_owned());
                } else {
                    skipped.push(format!("{target} · profile selection unavailable"));
                }
            }
        } else if doc.get("selected").is_some() {
            skipped.push("Invalid profile selections".into());
        }

        if let Some(products) = doc["products"].as_object() {
            for (key, raw) in products {
                let (Ok(id), Some(entries)) = (key.parse::<u16>(), raw["entries"].as_object())
                else {
                    skipped.push(format!("Product {key} · invalid profile group"));
                    continue;
                };
                let fields = ["settings", "preferences", "stage_options"];
                for field in fields {
                    if let Some(data) = raw.get(field)
                        && data
                            .as_object()
                            .is_none_or(|map| map.keys().any(|key| !entries.contains_key(key)))
                    {
                        skipped.push(format!("Product {key} · malformed or unassigned {field}"));
                    }
                }
                let mut group = Profiles::default();
                group.entries.clear();
                for (name, layers) in entries {
                    // Isolate each named entry together with its settings across
                    // transports. A bad field must not hide a sibling profile.
                    let mut single = json!({"selected":name, "entries": {(name):layers}});
                    for field in fields {
                        if let Some(data) = raw[field].get(name) {
                            single[field] = json!({(name):data});
                        }
                    }
                    if let Ok(entry) = serde_json::from_value::<Profiles>(single)
                        && entry.validate()
                        && entry
                            .assignments()
                            .filter_map(|a| a.name.as_ref())
                            .all(resolved)
                    {
                        group.entries.extend(entry.entries);
                        group.preferences.extend(entry.preferences);
                        group.stage_options.extend(entry.stage_options);
                        group.settings.extend(entry.settings);
                    } else {
                        skipped.push(format!(
                            "Product {key} · {name} · invalid data or unresolved macro"
                        ));
                    }
                }
                if let Some(slots) = raw["onboard"].as_object() {
                    for (slot, local) in slots {
                        if let Ok(id @ 1..=8) = slot.parse::<u8>()
                            && let Some(name) = local
                                .as_str()
                                .filter(|name| group.entries.contains_key(*name))
                        {
                            group.onboard.insert(id, name.to_string());
                            if let Ok(key) = serde_json::from_value::<Slot>(
                                raw["stored_slots"][id.to_string()].clone(),
                            ) && key.id == id
                            {
                                group.stored_slots.insert(id, key);
                            }
                        } else {
                            skipped.push(format!("Product {key} · invalid slot {slot}"));
                        }
                    }
                }
                if let Some(raw_maps) = raw.get("keymaps") {
                    if let Ok(maps) = serde_json::from_value::<
                        std::collections::BTreeMap<u8, std::collections::BTreeMap<u8, String>>,
                    >(raw_maps.clone())
                    {
                        for (slot, entries) in maps {
                            for (map, name) in entries {
                                if (1..=8).contains(&slot)
                                    && (1..=254).contains(&map)
                                    && group.entries.contains_key(&name)
                                {
                                    group.keymaps.entry(slot).or_default().insert(map, name);
                                } else {
                                    skipped.push(format!(
                                        "Product {key} · invalid keymap {map} in slot {slot}"
                                    ));
                                }
                            }
                        }
                    } else {
                        skipped.push(format!("Product {key} · invalid keymap links"));
                    }
                }
                if let Some(name) = raw["selected"]
                    .as_str()
                    .filter(|n| group.entries.contains_key(*n))
                {
                    group.selected = name.into();
                } else if let Some(first) = group.entries.keys().next() {
                    group.selected = first.clone();
                    skipped.push(format!(
                        "Product {key} · previous selection unavailable. Using {first}"
                    ));
                } else {
                    skipped.push(format!("Product {key} · no readable profiles"));
                    continue;
                }
                recovered.products.insert(id, group);
            }
        } else if doc.get("products").is_some() {
            skipped.push("Invalid catalog data".into());
        }
        if let Some(value) = doc.get("pending_switches") {
            if let Some(rows) = value.as_array().filter(|a| a.len() <= switches::LIMIT) {
                let mut seen = BTreeSet::new();
                for row in rows {
                    if let Ok(mut hint) = serde_json::from_value::<switches::Hint>(row.clone())
                        && switches::validate(std::slice::from_ref(&hint)).is_ok()
                        && hint.vacant(&recovered)
                        && seen.insert((hint.source.clone(), hint.button.clone()))
                    {
                        if hint
                            .suggestion
                            .as_ref()
                            .is_some_and(|t| !t.exists(&recovered))
                        {
                            hint.suggestion = None;
                        }
                        recovered.pending_switches.push(hint);
                    }
                }
                if recovered.pending_switches.len() != rows.len() {
                    skipped.push("Skipped invalid or duplicate imported profile switches".into());
                }
            } else {
                skipped.push("Invalid imported profile references".into());
            }
        }

        ensure!(
            !recovered.macros.is_empty()
                || !recovered.profiles.is_empty()
                || !recovered.products.is_empty(),
            "No readable profiles or macros found. Restore a known backup."
        );
        recovered.validate(model)?;
        Ok(Self {
            path,
            original,
            recovered,
            skipped,
        })
    }

    pub fn report(&self) -> String {
        let n = self.recovered.profiles.len()
            + self
                .recovered
                .products
                .values()
                .map(|p| p.entries.len())
                .sum::<usize>();
        let mut report = format!(
            "{n} profiles and {} macros can be restored.\n{}",
            self.recovered.macros.len(),
            self.path.display()
        );
        if !self.skipped.is_empty() {
            report.push_str("\n\nSkipped items, unresolved calls and selection changes\n");
            report.push_str(&self.skipped.join("\n"));
        }
        report
    }

    pub fn restore(self, model: &Model) -> Result<(Library, PathBuf)> {
        ensure!(
            Library::path(model)? == self.path,
            "The settings folder changed. Reopen the app."
        );
        self.commit()
    }

    fn commit(self) -> Result<(Library, PathBuf)> {
        let _lock = crate::storage::lock_workspace_file(&self.path)?;
        ensure!(
            fs::symlink_metadata(&self.path)?.is_file() && fs::read(&self.path)? == self.original,
            "The library changed since review. Reopen the app before restoring."
        );
        let mut copy = tempfile::Builder::new()
            .prefix("library-before-recovery-")
            .suffix(".json")
            .tempfile_in(self.path.parent().unwrap())?;
        copy.write_all(&self.original)?;
        copy.as_file().sync_all()?;
        ensure!(
            fs::read(copy.path())? == self.original,
            "Could not verify the backup"
        );
        let (_, backup) = copy.keep()?;
        persist_checked(&self.path, Some(&self.original), &self.recovered).with_context(|| {
            format!(
                "Recovery stopped. The original was saved to {}",
                backup.display()
            )
        })?;
        Ok((self.recovered, backup))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::{ActionKind, Binding};
    use crate::product::Preference;

    fn damaged() -> (Library, Vec<u8>) {
        let draft = Sequence {
            name: "Unfinished 例".into(),
            steps: vec![Step::Down(4), Step::Delay(20)],
        };
        assert!(draft.encode().is_err());
        let mut p = Profile::default();
        p.maps.insert(
            2,
            Binding {
                kind: ActionKind::MacroRepeat,
                value: 0,
                ..Binding::default()
            },
        );
        p.macro_names.insert(2, draft.name.clone());
        let mut group = Profiles::default();
        group
            .preferences
            .entry(group.selected.clone())
            .or_default()
            .insert("color".into(), Preference::Color([9, 8, 7]));
        let library = Library {
            pending_switches: Default::default(),
            folders: Default::default(),
            onboard: BTreeMap::from([(1, p.name.clone())]),
            stored_slots: Default::default(),
            macros: vec![draft],
            selected: BTreeMap::from([(p.target, p.name.clone())]),
            profiles: vec![p.clone()],
            products: BTreeMap::from([(167, group)]),
        };
        let mut damaged = json!(library);
        p.name = "Broken".into();
        p.active = usize::MAX;
        damaged["profiles"].as_array_mut().unwrap().push(json!(p));
        p.active = 0;
        p.name = "Unresolved".into();
        p.macro_names.insert(2, "Absent".into());
        damaged["profiles"].as_array_mut().unwrap().push(json!(p));
        damaged["macros"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"not a sequence"}));
        damaged["products"]["167"]["selected"] = json!("Missing");
        damaged["products"]["167"]["entries"]["Missing"] = json!([]);
        (library, serde_json::to_vec(&damaged).unwrap())
    }

    #[test]
    fn recovery_preview_is_read_only_and_restore_preserves_original_and_drafts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.json");
        let (expected, raw) = damaged();
        fs::write(&path, &raw)?;
        let model = default_route().model;
        let review = Recovery::inspect(path.clone(), model)?;
        assert_eq!(review.recovered, expected);
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        assert_eq!(fs::read(&path)?, raw);
        for skip in ["Broken", "Unresolved", "Missing", "Macro 2"] {
            assert!(review.report().contains(skip));
        }
        let (recovered, backup) = review.commit()?;
        assert_eq!(fs::read(backup)?, raw);
        assert_eq!(expected, recovered);
        assert_eq!(Library::decode(model, Some(&fs::read(path)?))?, expected);
        Ok(())
    }

    #[test]
    fn recovery_retains_only_valid_unassigned_profile_hints_and_drops_stale_targets() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("switches.json");
        let (lib, raw) = damaged();
        let mut doc: Value = serde_json::from_slice(&raw)?;
        let mut hint = switches::Hint {
            source: switches::Local {
                model: WIRED,
                name: lib.profiles[0].name.clone(),
            },
            source_id: Some("source".into()),
            button: switches::Button::Mouse(3),
            target: switches::Reference {
                model: WIRED,
                id: "missing".into(),
                lighting: None,
            },
            suggestion: Some(switches::Local {
                model: WIRED,
                name: "Broken".into(),
            }),
        };
        let mut occupied = hint.clone();
        occupied.button = switches::Button::Mouse(2);
        doc["pending_switches"] = json!([hint, hint, occupied, {}]);
        fs::write(&path, serde_json::to_vec(&doc)?)?;
        let preview = Recovery::inspect(path, default_route().model)?;
        hint.suggestion = None;
        assert_eq!(preview.recovered.pending_switches, [hint]);
        assert!(
            preview
                .report()
                .contains("Skipped invalid or duplicate imported profile switches")
        );
        Ok(())
    }

    #[test]
    fn recovery_keeps_empty_loops_but_skips_unmatched_markers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("loops.json");
        let valid = Sequence {
            name: "Draft".into(),
            steps: vec![Step::LoopStart(2), Step::LoopEnd],
        };
        let invalid = Sequence {
            name: "Broken".into(),
            steps: vec![Step::LoopEnd],
        };
        let lib = Library {
            macros: vec![invalid, valid.clone()],
            ..Default::default()
        };
        fs::write(&path, serde_json::to_vec(&lib)?)?;
        let preview = Recovery::inspect(path, default_route().model)?;
        assert_eq!(preview.recovered.macros, vec![valid]);
        assert!(preview.report().contains("Unmatched End Loop"));
        Ok(())
    }

    #[test]
    fn ambiguous_macro_names_never_silently_redirect_recovered_buttons() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.json");
        let (old, raw) = damaged();
        let mut data: Value = serde_json::from_slice(&raw)?;
        data["macros"][1]["name"] = json!(old.macros[0].name);
        fs::write(&path, serde_json::to_vec(&data)?)?;
        let preview = Recovery::inspect(path, default_route().model)?;
        assert_eq!(preview.recovered.macros, old.macros);
        assert!(preview.recovered.profiles.is_empty());
        assert!(preview.recovered.selected.is_empty());
        assert!(preview.report().contains("Desktop"));
        Ok(())
    }

    #[test]
    fn recovery_preserves_orphaned_and_cyclic_calls_as_inactive_rows() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("dependencies.json");
        let (mut lib, _) = damaged();
        let parent = lib.macros[0].name.clone();
        lib.macros[0].steps = vec![Step::Macro("Middle".into())];
        let call = |name: &str, target: &str| Sequence {
            name: name.into(),
            steps: vec![Step::Macro(target.into())],
        };
        let leaf = |ms| Sequence {
            name: "Child".into(),
            steps: vec![Step::Delay(ms)],
        };
        lib.macros.extend([
            call("Middle", "Child"),
            leaf(150),
            leaf(500),
            call("Missing", "Unavailable"),
            call("A", "B"),
            call("B", "A"),
            Sequence {
                name: "Broken".into(),
                steps: vec![Step::LoopEnd],
            },
        ]);
        let products = lib.products.get_mut(&167).unwrap();
        products.copy_active("Game".into(), false);
        products.entries.get_mut("Game").unwrap()[0].insert(
            "Button".into(),
            crate::product::Assignment {
                binding: lib.profiles[0].maps[&2].clone(),
                name: Some(parent.clone()),
            },
        );
        assert!(products.validate());
        fs::write(&path, serde_json::to_vec(&lib)?)?;
        let preview = Recovery::inspect(path, default_route().model)?;
        let report = preview.report();
        for issue in [
            &parent[..],
            "Middle",
            "Missing",
            "“A”",
            "“B”",
            "Desktop",
            "Game",
        ] {
            assert!(report.contains(issue), "{report}");
        }
        let mut recovered = preview.recovered;
        assert!(recovered.profiles.is_empty());
        assert!(recovered.selected.is_empty());
        assert_eq!(recovered.products[&167].entries.len(), 1);
        assert_eq!(recovered.products[&167].selected, "Default");
        let macros = &mut recovered.macros;
        assert_eq!(macros.len(), 6);
        // An unrelated, later import with the missing name must not activate a call.
        macros.push(Sequence {
            name: "Unavailable".into(),
            steps: vec![Step::Delay(100)],
        });
        Sequence::dependency_order(macros.iter(), macros)?;
        for m in &macros[..6] {
            if m.name == "Child" {
                assert_eq!(m, &leaf(150));
                continue;
            }
            assert!(matches!(m.steps.as_slice(), [Step::LegacyMacro(_)]));
            assert!(m.encode_in(macros).is_err());
        }
        Ok(())
    }

    #[test]
    fn recovery_keeps_verified_nested_calls_including_repeated_children() {
        let mut macros = vec![
            Sequence {
                name: "Parent".into(),
                steps: vec![Step::Macro("Child".into()); 2],
            },
            Sequence {
                name: "Child".into(),
                steps: vec![Step::Delay(50)],
            },
        ];
        let mut report = vec![];
        let verified = recover_links(&mut macros, &BTreeSet::new(), &mut report);
        assert!(verified.contains("Parent"));
        assert!(report.is_empty());
        assert_eq!(
            macros[0].resolved(&macros).unwrap().steps,
            [Step::Delay(50), Step::Delay(50)]
        );
    }

    #[test]
    fn stale_recovery_or_malformed_json_cannot_overwrite_live_data() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.json");
        let (expected, raw) = damaged();
        let model = default_route().model;
        fs::write(&path, &raw)?;
        let old = Recovery::inspect(path.clone(), model)?;
        assert!(expected.save_at(&path, model, &Library::default()).is_err());
        assert_eq!(fs::read(&path)?, raw);
        fs::write(&path, b"{")?;
        assert!(old.commit().is_err());
        assert!(Recovery::inspect(path.clone(), model).is_err());
        assert_eq!(fs::read(&path)?, b"{");
        let good = serde_json::to_vec(&expected)?;
        fs::write(&path, &good)?;
        assert!(Recovery::inspect(path.clone(), model).is_err());
        assert_eq!(fs::read(path)?, good);
        Ok(())
    }

    #[test]
    fn library_and_label_saves_check_foreign_edits_and_writer_lock() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.json");
        let (lib, _) = damaged();
        let model = default_route().model;
        lib.save_at(&path, model, &Library::default())?;
        let stale = fs::read(&path)?;
        assert!(
            Library::default()
                .save_at(&path, model, &Library::default())
                .is_err()
        );
        assert_eq!(fs::read(&path)?, stale);
        let path = dir.path().join("cache.labels.json");
        let names = BTreeMap::from([(2u16, "Name".to_string())]);
        Library::remember_labels_at(&path, &names)?;
        let before = fs::read(&path)?;
        let edit = BTreeMap::from([(2u16, "Edited".to_string())]);
        let lock = crate::storage::lock(&path)?;
        assert!(Library::remember_labels_at(&path, &edit).is_err());
        drop(lock);
        assert_eq!(fs::read(&path)?, before);
        fs::write(&path, b"other writer")?;
        assert!(persist_checked(&path, None, &edit).is_err());
        assert!(persist_checked(&path, Some(&before), &edit).is_err());
        assert!(Library::remember_labels_at(&path, &edit).is_err());
        assert_eq!(fs::read(path)?, b"other writer");
        Ok(())
    }
}

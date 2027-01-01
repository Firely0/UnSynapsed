//! A profile or database is its own namespace. XML exports and loose
//! Synapse JSON records are each collected together so calls can span files.
use super::{Folders, Group, Library, Sequence, Step, sources};
use anyhow::{Result, ensure};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Default)]
pub(super) struct Batch {
    pub(super) json: super::json::Budget,
    groups: Vec<(Vec<Sequence>, Folders)>,
    macros: usize,
    events: usize,
    pub(super) skipped: usize,
}

impl Batch {
    /// Resolve against the complete source before discarding any rows. An
    /// invalid namesake still makes a name or GUID ambiguous. Never consult
    /// the user's library or any other input namespace during recovery.
    pub(super) fn review<'a>(
        &mut self,
        candidates: impl Iterator<Item = (&'a str, Result<Sequence>)>,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<Sequence>> {
        let mut drafts = Vec::new();
        let mut events = self.events;
        for (name, result) in candidates {
            ensure!(
                self.macros + self.skipped + drafts.len() < sources::MAX_FILES,
                "Too many macros in one import"
            );
            match result {
                Ok(seq) => {
                    events += seq.steps.len();
                    ensure!(events <= 1_000_000, "Too many macro events in one import");
                    drafts.push(seq);
                }
                Err(reason) => {
                    self.skipped += 1;
                    let name: String = name.chars().take(100).collect();
                    let reason: String = format!("{reason:#}").chars().take(512).collect();
                    warnings.push(format!("Skipped macro {name} · {reason}"));
                }
            }
        }
        let issues = dependency_issues(&drafts);
        let mut accepted = Vec::new();
        for (seq, issue) in drafts.into_iter().zip(issues) {
            if let Some(reason) = issue {
                self.skipped += 1;
                self.events += seq.steps.len();
                warnings.push(format!("Skipped macro {} · {reason}", seq.name));
            } else {
                accepted.push(seq);
            }
        }
        Ok(accepted)
    }

    pub(super) fn add(
        &mut self,
        drafts: Vec<Sequence>,
        folders: Folders,
        pending: usize,
    ) -> Result<()> {
        self.macros += drafts.len();
        self.events += drafts.iter().map(|seq| seq.steps.len()).sum::<usize>();
        ensure!(
            self.macros + self.skipped + pending <= sources::MAX_FILES,
            "Too many macros in one import"
        );
        ensure!(
            self.events <= 1_000_000,
            "Too many macro events in one import"
        );
        if !drafts.is_empty() {
            self.groups.push((drafts, folders));
        }
        Ok(())
    }

    pub(super) fn finish(mut self, mut warnings: Vec<String>) -> Result<Group> {
        if self.macros == 0
            && let Some(reason) = warnings.first()
        {
            anyhow::bail!("No macros could be imported. {reason}");
        }
        ensure!(self.macros > 0, "No macros found");
        for (drafts, folders) in &mut self.groups {
            // Within one source duplicate names are legal for independent
            // actions, but a name-only folder record cannot distinguish them.
            if folders.is_empty() {
                continue;
            }
            let mut names = BTreeSet::new();
            for seq in drafts {
                if !names.insert(&seq.name) {
                    let path = folders.entries.remove(&seq.name);
                    let date = folders.created.remove(&seq.name);
                    let mode = folders.delay_modes.remove(&seq.name);
                    if path.is_some() || date.is_some() || mode.is_some() {
                        warnings.push(format!("“{}” has multiple definitions. Skipped its ambiguous folder and recording metadata.", seq.name));
                    }
                }
            }
        }
        // Single-file backups must retain their original order. The usual
        // flat collection also gets one pass through the name resolver.
        let flat = self.groups.iter().all(|(seqs, folders)| {
            folders.is_empty()
                && !seqs
                    .iter()
                    .any(|s| s.steps.iter().any(|a| matches!(a, Step::Macro(_))))
        });
        let (drafts, folders) = if self.groups.len() == 1 {
            self.groups.pop().unwrap()
        } else if flat {
            (
                self.groups.into_iter().flat_map(|g| g.0).collect(),
                Folders::default(),
            )
        } else {
            let mut staging = Library::default();
            for (seqs, metadata) in self.groups {
                let first = staging.macros.len();
                let names = staging.merge_group(&seqs, &Default::default())?;
                staging
                    .folders
                    .import(&metadata, &staging.macros[first..], Some(&names));
            }
            (staging.macros, staging.folders)
        };
        Sequence::dependency_order(&drafts, &drafts)?;
        Ok(Group {
            drafts,
            folders,
            warnings,
            skipped: self.skipped,
        })
    }
}

// Process children first, propagating failures up every incoming edge.
// Remaining nodes are in a cycle or depend on one. Keep the original order
// for the preview even for a diamond or a very deep chain.
fn dependency_issues(drafts: &[Sequence]) -> Vec<Option<String>> {
    let mut names = BTreeMap::new();
    for (i, seq) in drafts.iter().enumerate() {
        names
            .entry(seq.name.as_str())
            .and_modify(|id| *id = None)
            .or_insert(Some(i));
    }
    let mut callers = vec![vec![]; drafts.len()];
    let mut pending = vec![0; drafts.len()];
    let mut issues = vec![None; drafts.len()];
    let mut ready = VecDeque::new();
    let missing = |i: usize, row: usize, child: &str| {
        format!(
            "“{}” row {row} references a missing or ambiguous macro “{child}”",
            drafts[i].name
        )
    };
    for (i, seq) in drafts.iter().enumerate() {
        for (row, step) in seq.steps.iter().enumerate() {
            if let Step::Macro(child) = step {
                if let Some(&Some(id)) = names.get(child.as_str()) {
                    callers[id].push((i, row + 1));
                    pending[i] += 1;
                } else {
                    issues[i].get_or_insert_with(|| missing(i, row + 1, child));
                }
            }
        }
        if pending[i] == 0 {
            ready.push_back(i);
        }
    }
    while let Some(id) = ready.pop_front() {
        for &(parent, row) in &callers[id] {
            if issues[id].is_some() {
                issues[parent].get_or_insert_with(|| missing(parent, row, &drafts[id].name));
            }
            pending[parent] -= 1;
            if pending[parent] == 0 {
                ready.push_back(parent);
            }
        }
    }
    for (id, count) in pending.into_iter().enumerate() {
        if count != 0 {
            for &(caller, _) in &callers[id] {
                issues[caller].get_or_insert_with(|| {
                    format!("Circular macro reference to “{}”", drafts[id].name)
                });
            }
        }
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synapse::{merge_preview, read_group};

    fn xml(name: &str, id: &str, events: &str) -> String {
        format!(
            "<Macro><Name>{name}</Name><Guid>{id}</Guid><MacroEvents>{events}</MacroEvents><Version>4</Version></Macro>"
        )
    }
    fn call(id: &str) -> String {
        format!("<MacroEvent><Type>7</Type><guid>{id}</guid></MacroEvent>")
    }
    const DELAY: &str = "<MacroEvent><Type>0</Type><Number>0.050</Number></MacroEvent>";

    #[test]
    fn independent_xml_survives_failed_children_but_never_uses_a_local_namesake() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let paths = ["tap.xml", "bad.xml", "parents.xml"].map(|p| dir.path().join(p));
        std::fs::write(&paths[0], xml("Keep", "good", DELAY))?;
        std::fs::write(
            &paths[2],
            format!(
                "<Macros>{}{}{}</Macros>",
                xml("Parent", "p", &call("b")),
                xml("Grandparent", "g", &call("p")),
                xml("Independent", "i", &call("good"))
            ),
        )?;
        let mut before = Library::default();
        before.macros.push(Sequence {
            name: "Save".into(),
            steps: vec![Step::Delay(999)],
        });
        for invalid in [
            xml("Save", "b", "<MacroEvent><Type>999</Type></MacroEvent>"),
            xml("Save", "b", DELAY).replace("<Macro>", "<Macro><Type>phased</Type>"),
            xml(
                "Save",
                "b",
                "<MacroEvent><Type>1</Type><KeyEvent><Makecode>65</Makecode><State>1</State></KeyEvent></MacroEvent>",
            ),
        ] {
            std::fs::write(&paths[1], invalid)?;
            let group = read_group(&paths)?;
            assert_eq!(group.skipped, 3);
            assert_eq!(group.drafts.len(), 2);
            assert_eq!(group.drafts[1].steps, [Step::Macro("Keep".into())]);
            let (saved, report) = merge_preview(&before, group)?;
            for name in ["Save", "Parent", "Grandparent"] {
                assert!(
                    report.contains(&format!("Skipped macro {name} · ")),
                    "{report}"
                );
            }
            assert!(report.contains("references a missing or ambiguous macro “Save”"));
            assert_eq!(saved.macros[0], before.macros[0]);
            assert_eq!(saved.macros.len(), 3);
            assert_eq!(merge_preview(&saved, read_group(&paths)?)?.0, saved);
            assert!(read_group(&paths[1..2]).is_err());
            let Err(error) =
                crate::synapse::merge_complete(&before, read_group(&paths)?, &Default::default())
            else {
                panic!("a partial import cannot be saved without review");
            };
            assert!(
                error
                    .to_string()
                    .contains("Some macros could not be imported")
            );
        }
        Ok(())
    }

    #[test]
    fn cycles_ambiguous_ids_and_broken_diamonds_do_not_escape_their_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("group.xml");
        let docs = [
            xml("Keep", "valid", DELAY),
            xml("Cycle A", "a", &call("b")),
            xml("Cycle B", "b", &call("a")),
            xml("Cyclic parent", "parent", &call("b")),
            xml("Left", "left", &call("absent")),
            xml("Right", "right", &call("absent")),
            xml("Both", "both", &(call("left") + &call("right"))),
            xml("Unique", "duplicate", DELAY),
            xml(
                "Failed",
                "duplicate",
                "<MacroEvent><Type>unknown</Type></MacroEvent>",
            ),
            xml("Ambiguous", "ambiguous", &call("duplicate")),
        ];
        std::fs::write(&path, format!("<Macros>{}</Macros>", docs.concat()))?;
        let group = read_group(&[path])?;
        assert_eq!(group.skipped, 8);
        assert_eq!(
            group
                .drafts
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            ["Keep", "Unique"]
        );
        assert!(group.warnings.iter().any(|s| s.contains("Circular macro")));
        Ok(())
    }

    #[test]
    fn invalid_editor_rows_and_their_callers_leave_independent_exports_reviewable() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("macros.json");
        let data = serde_json::json!([
            {"name":"Parent","guid":"a","macroEvents":[{"Type":7,"guid":"b"}]},
            {"name":"Bad","guid":"b","macroEvents":[{"Type":999}]},
            {"name":"Good","guid":"g","macroEvents":[{"Type":0,"Number":0.1}]}
        ]);
        std::fs::write(&path, serde_json::to_vec(&data)?)?;
        let group = read_group(&[path])?;
        assert_eq!(group.skipped, 2);
        assert_eq!(group.drafts.len(), 1);
        assert_eq!(group.drafts[0].name, "Good");
        Ok(())
    }

    #[test]
    fn accounts_with_overlapping_ids_never_supply_each_others_missing_children() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut paths = vec![];
        for (account, docs) in [
            (
                "first",
                [
                    xml("Press", "same", DELAY),
                    xml("One", "owner", &call("same")),
                ],
            ),
            (
                "second",
                [
                    xml("Release", "same", DELAY),
                    xml("Two", "owner", &call("same")),
                ],
            ),
            (
                "third",
                [
                    xml("Independent", "other", DELAY),
                    xml("Broken", "caller", &call("same")),
                ],
            ),
        ] {
            let root = dir.path().join(account).join("Emily3").join("Macros");
            std::fs::create_dir_all(&root)?;
            for (i, data) in docs.into_iter().enumerate() {
                let path = root.join(format!("{i}.xml"));
                std::fs::write(&path, data)?;
                paths.push(path);
            }
        }
        let group = read_group(&paths)?;
        assert_eq!(group.skipped, 1);
        assert_eq!(group.drafts.len(), 5);
        for (name, expected) in [("One", "Press"), ("Two", "Release")] {
            let seq = group.drafts.iter().find(|m| m.name == name).unwrap();
            assert_eq!(seq.steps, [Step::Macro(expected.into())]);
        }
        assert!(group.warnings.iter().any(|s| s.contains("Broken")));
        Ok(())
    }

    #[test]
    fn rejected_rows_still_consume_the_batch_limit() {
        let mut batch = Batch::default();
        let failed =
            (0..sources::MAX_FILES).map(|_| ("bad", Err(anyhow::anyhow!("Missing macro"))));
        assert!(batch.review(failed, &mut vec![]).unwrap().is_empty());
        assert!(
            batch
                .add(vec![Sequence::default()], Folders::default(), 0)
                .is_err()
        );
    }

    #[test]
    fn independent_files_do_not_pass_metadata_or_calls_to_a_namesake() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let native = dir.path().join("backup.json");
        let vendor = dir.path().join("Macros.json");
        let mut folders = Folders::default();
        folders.attach("Copy", &["Work".into()]);
        folders.set_delay_mode("Copy", 2);
        let data = serde_json::json!({"folders":folders,"macros":[
            Sequence{name:"Copy".into(), steps:vec![Step::Delay(30)]},
            Sequence{name:"Caller".into(), steps:vec![Step::Macro("Copy".into())]}
        ]});
        std::fs::write(&native, serde_json::to_vec(&data)?)?;
        std::fs::write(&vendor, br#"{"macros":[{"name":"Copy","schedule":{"entries":[{"componentIdentifier":"KeyA","actions":[{"startTime":0,"endTime":7}]}]}}]}"#)?;
        for (files, name) in [
            ([native.clone(), vendor.clone()], "Copy"),
            ([vendor, native], "Copy (2)"),
        ] {
            let (saved, _) = merge_preview(&Library::default(), read_group(&files)?)?;
            assert_eq!(saved.macros.len(), 3);
            assert_eq!(saved.folders.entries.len(), 1);
            assert_eq!(saved.folders.entries[name], ["Work"]);
            assert_eq!(saved.folders.delay_mode(name), 2);
            let caller = saved.macros.iter().find(|s| s.name == "Caller").unwrap();
            assert_eq!(caller.steps, [Step::Macro(name.to_owned())]);
            let (again, _) = merge_preview(&saved, read_group(&files)?)?;
            assert_eq!(again, saved);
        }
        Ok(())
    }
}

//! Profile and assignment choices for an immutable installed-store snapshot.
//! A name is only a display label. Selection stays tied to the original
//! model and record position, including same-named profiles in other accounts.

use super::*;
use crate::profile_file::Choice;

pub struct ProfileChoice {
    pub choice: Choice,
    pub active: bool,
}

#[derive(Default)]
pub struct Installed {
    models: BTreeMap<u16, Vec<ProfileChoice>>,
}

impl Installed {
    pub fn rows(&self) -> impl Iterator<Item = (u16, usize, &ProfileChoice)> {
        self.models.iter().flat_map(|(&pid, rows)| {
            rows.iter()
                .enumerate()
                .map(move |(index, row)| (pid, index, row))
        })
    }

    pub fn row_mut(&mut self, pid: u16, index: usize) -> Option<&mut ProfileChoice> {
        self.models.get_mut(&pid)?.get_mut(index)
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    /// The first read discovers all references. A later review can remove
    /// the last assignment that needed an unavailable macro store.
    pub(super) fn needs_macros(&self) -> bool {
        self.is_empty()
            || self.rows().any(|(_, _, row)| {
                row.choice.enabled && row.choice.assignments.iter().any(|m| m.enabled)
            })
    }

    pub(super) fn filter(
        &mut self,
        pid: u16,
        records: &mut Vec<records::Record>,
        macros: &[Value],
    ) {
        if records.is_empty() {
            return;
        }
        // The snapshot never takes new records during review. Populate
        // checkboxes once, before conversion, even for a failed assignment.
        let rows = self.models.entry(pid).or_insert_with(|| {
            let mut names = BTreeMap::new();
            for m in macros {
                if let Some(id) = m["guid"].as_str() {
                    // A missing or ambiguous reference remains checked. Only
                    // an explicit choice can remove it from a strict profile.
                    let name = m["name"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty() && s.len() <= 512 && !s.contains('\0'));
                    names.entry(id).and_modify(|n| *n = None).or_insert(name);
                }
            }
            records
                .iter_mut()
                .map(|record| {
                    let mut choice = Choice::new(record.data["name"].as_str().unwrap());
                    for id in package::references(&mut record.data, pid) {
                        choice.add(
                            &id,
                            names
                                .get(id.as_str())
                                .copied()
                                .flatten()
                                .unwrap_or_default(),
                        );
                    }
                    ProfileChoice {
                        choice,
                        active: record.active,
                    }
                })
                .collect()
        });
        let mut rows = rows.iter();
        records.retain_mut(|record| {
            let Some(row) = rows.next().filter(|r| r.choice.enabled) else {
                return false;
            };
            package::apply_assignments(&mut record.data, pid, &row.choice);
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::Step;
    use fixtures::{doc, example};
    use serde_json::json;

    const MODEL: u16 = 167;

    fn records(root: &str, pid: u16, parent: &str, leaf: &str) -> Vec<Value> {
        let path = format!("/{root}/devices/{pid}/profiles/");
        let mut source = example();
        source["sidePanelMappings"]["12ButtonSide"][0]["macroGroup"]["guid"] = json!(parent);
        source["sidePanelMappings"]["12ButtonSide"][1] = json!({
            "inputID":"KEY_1","isHyperShift":true,"outputType":"macroGroup",
            "macroGroup":{"guid":leaf,"macroPlaybackOption":"Once"}
        });
        vec![
            json!({"path":path,"common":{"itemsMap":{"id":true}}}),
            doc(&format!("{path}id"), source),
        ]
    }

    fn macros() -> Vec<Value> {
        vec![
            json!({"name":"Parent","guid":"g","appEngine":{"events":[{"type":"macro","flag":0,"guid":"child"}]}}),
            json!({"name":"Leaf","guid":"child","appEngine":{"events":[{"type":"delay","ms":13}]}}),
            json!({"name":"Parent","guid":"other","appEngine":{"events":[{"type":"delay","ms":17}]}}),
            json!({"name":"Unrelated","guid":"unrelated","appEngine":{"events":[{"type":"delay","ms":21}]}}),
        ]
    }

    fn configure(snapshot: &mut Snapshot, pid: u16, index: usize, enabled: bool, omit: &str) {
        let choice = &mut snapshot.installed.row_mut(pid, index).unwrap().choice;
        choice.select(enabled);
        for assignment in &mut choice.assignments {
            assignment.enabled = assignment.name != omit;
        }
    }

    #[test]
    fn installed_profiles_filter_before_assignment_resolution_and_collision_checks() -> Result<()> {
        for single in [false, true] {
            let mut docs = vec![];
            for pid in [WIRED, MODEL] {
                docs.extend(records("second", pid, "g", "child"));
                docs.extend(records("first", pid, "other", "unrelated"));
            }
            let mut snapshot = fixtures::installed(
                docs.clone(),
                macros(),
                vec![doc(
                    "/macro/editorProfiles/id",
                    json!({"type":"folder","name":"Games","date":21,"childs":[
                        {"type":"file","guid":"child","date":23},
                        {"type":"file","guid":"other","date":24}
                    ]}),
                )],
            );
            let mut before = Library::default();
            before.products.insert(MODEL, Default::default());
            let run = |s: &mut Snapshot, lib: &Library| {
                s.preview(
                    None,
                    lib,
                    single.then_some(MODEL),
                    true,
                    false,
                    &Default::default(),
                )
                .map(|r| r.0)
            };
            let all = run(&mut snapshot, &before)?;
            assert_eq!(all.macros.len(), 4);
            assert_eq!(
                snapshot.installed.rows().count(),
                if single { 2 } else { 4 }
            );
            for pid in [WIRED, MODEL] {
                if single && pid == WIRED {
                    continue;
                }
                configure(&mut snapshot, pid, 0, false, "");
                // Unchecking a direct binding cannot remove a still-required
                // nested macro, or select its same-named counterpart.
                configure(&mut snapshot, pid, 1, true, "Leaf");
            }
            let result = run(&mut snapshot, &before)?;
            assert_eq!(result.macros.len(), 2);
            let steps = |name: &str| &result.macros.iter().find(|m| m.name == name).unwrap().steps;
            assert_eq!(steps("Parent").as_slice(), [Step::Macro("Leaf".into())]);
            assert_eq!(steps("Leaf").as_slice(), [Step::Delay(13)]);
            assert_eq!(result.folders.entries["Leaf"], ["Games"]);
            assert_eq!(result.folders.created["Leaf"], 23);
            let profiles = &result.products[&MODEL];
            assert_eq!(profiles.selected, "Default");
            assert_eq!(profiles.entries.len(), 2);
            let layers = &profiles.entries["First"];
            assert_eq!(layers[0]["side-3-KEY_2"].name.as_deref(), Some("Parent"));
            assert!(layers[1].is_empty());
            if !single {
                assert_eq!(result.profiles.len(), 1);
                assert_eq!(result.profiles[0].macro_names.len(), 1);
                assert_eq!(result.profiles[0].macro_names[&65], "Parent");
                configure(&mut snapshot, WIRED, 1, false, "");
            }
            let generic = run(&mut snapshot, &before)?;
            assert!(generic.profiles.is_empty());
            assert_eq!(run(&mut snapshot, &generic)?, generic);
            configure(&mut snapshot, MODEL, 1, true, "Parent");
            let leaf = run(&mut snapshot, &before)?;
            assert_eq!(leaf.macros.len(), 1);
            assert_eq!(leaf.macros[0].name, "Leaf");
            assert_eq!(snapshot.stores["nodes"].rows.as_ref().unwrap(), &docs);
        }
        Ok(())
    }

    #[test]
    fn a_strict_profile_can_be_reviewed_and_recovered_only_by_explicit_omission() -> Result<()> {
        let docs = records("account", WIRED, "lost", "child");
        assert!(fixtures::convert(&Library::default(), &docs, &macros()).is_err());
        let mut snapshot = fixtures::installed(docs, macros(), vec![]);
        let run = |s: &mut Snapshot| {
            s.preview(
                None,
                &Library::default(),
                None,
                true,
                false,
                &Default::default(),
            )
        };
        let (failed, report) = run(&mut snapshot)?;
        assert_eq!(failed, Library::default());
        assert!(report.contains("Missing macro"));
        let row = snapshot.installed.row_mut(WIRED, 0).unwrap();
        let missing = row
            .choice
            .assignments
            .iter_mut()
            .find(|row| row.name.is_empty())
            .unwrap();
        assert!(missing.enabled);
        missing.enabled = false;
        let (recovered, _) = run(&mut snapshot)?;
        assert_eq!(recovered.profiles.len(), 1);
        assert_eq!(recovered.profiles[0].macro_names.len(), 1);
        assert_eq!(recovered.macros.len(), 1);
        assert_eq!(recovered.macros[0].name, "Leaf");
        Ok(())
    }

    #[test]
    fn a_missing_macro_store_is_no_longer_required_after_all_references_are_removed() -> Result<()>
    {
        let docs = records("account", WIRED, "lost", "child");
        let mut snapshot = fixtures::installed(docs, vec![], vec![]);
        snapshot.stores.get_mut("macros").unwrap().rows = Err("Unavailable".into());
        let run = |s: &mut Snapshot, named| {
            s.preview(
                None,
                &Library::default(),
                None,
                true,
                named,
                &Default::default(),
            )
        };
        let (failed, report) = run(&mut snapshot, true)?;
        assert_eq!(failed, Library::default());
        assert!(report.contains("Unavailable"));
        for item in &mut snapshot
            .installed
            .row_mut(WIRED, 0)
            .unwrap()
            .choice
            .assignments
        {
            item.enabled = false;
        }
        let (kept, _) = run(&mut snapshot, false)?;
        assert_eq!(kept.profiles.len(), 1);
        assert!(kept.macros.is_empty());
        assert!(kept.profiles[0].macro_names.is_empty());
        Ok(())
    }
}

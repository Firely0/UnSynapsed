//! A profile or database is its own namespace. XML exports and loose
//! Synapse JSON records are each collected together so calls can span files.
use super::{Folders, Group, Library, Sequence, Step, sources};
use anyhow::{Result, ensure};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Batch {
    groups: Vec<(Vec<Sequence>, Folders)>,
    macros: usize,
    events: usize,
}

impl Batch {
    pub(super) fn add(
        &mut self,
        drafts: Vec<Sequence>,
        folders: Folders,
        pending: usize,
    ) -> Result<()> {
        self.macros += drafts.len();
        self.events += drafts.iter().map(|seq| seq.steps.len()).sum::<usize>();
        ensure!(
            self.macros + pending <= sources::MAX_FILES,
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
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synapse::{merge_preview, read_group};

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

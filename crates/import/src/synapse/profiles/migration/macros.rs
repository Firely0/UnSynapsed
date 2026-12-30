//! Resolve calls inside the selected account before naming duplicate rows.
//! An unavailable child cannot be supplied by a similarly named local macro.
use super::*;
use crate::bindings::Step;

impl Source {
    pub(super) fn sequences(&mut self, records: Vec<xml::Record>) -> Result<()> {
        let mut ids = BTreeMap::<_, usize>::new();
        let mut originals = BTreeMap::<String, Vec<Option<String>>>::new();
        let mut uncertain = false;
        for r in &records {
            if let Some(id) = &r.guid {
                *ids.entry(id.clone()).or_default() += 1;
            }
            if !r.is_folder {
                uncertain |= r.uncertain_keys;
                originals
                    .entry(r.name.clone())
                    .or_default()
                    .push(r.guid.clone());
            }
        }
        if uncertain {
            self.warnings
                .push("Check versionless key codes in the macro editor.".into());
        }
        xml::attach_folders(&records, &mut self.folders);
        let mut batch = synapse::batch::Batch::default();
        let candidates = xml::candidates(&records).map(|(name, result)| {
            let result = result.and_then(|seq| {
                ensure!(
                    !seq.steps
                        .iter()
                        .any(|s| matches!(s, Step::Launch { .. } | Step::RunCommand(_))),
                    "Commands and launch actions require a separate macro review."
                );
                Ok(seq)
            });
            (name, result)
        });
        let drafts = batch.review(candidates, &mut self.warnings)?;
        self.skipped += batch.skipped;
        let mut counts = BTreeMap::<String, usize>::new();
        for d in &drafts {
            *counts.entry(d.name.clone()).or_default() += 1;
        }
        let mut used = originals.keys().cloned().collect::<BTreeSet<_>>();
        let mut seen = BTreeMap::<String, usize>::new();
        for mut seq in drafts {
            let source = &originals[&seq.name];
            let index = seen.entry(seq.name.clone()).or_default();
            // review keeps source order. When a namesake failed we cannot
            // associate the surviving row with an ID by position.
            let guid = if source.len() == counts[&seq.name] {
                source[*index]
                    .as_ref()
                    .filter(|id| ids[*id] == 1 && switches::identifier(id))
                    .cloned()
            } else {
                None
            };
            if *index != 0 {
                seq.name = unique(&mut used, &seq.name, 99)?;
            }
            *index += 1;
            self.macros.push(Macro {
                selected: false,
                guid,
                sequence: seq,
            });
        }
        Ok(())
    }
}

/// Keep precisely the selected roots and the dependency closure of their
/// accepted assignments. An unsupported button must not pull in private data.
pub(super) fn retain(
    lib: &mut Library,
    mut roots: BTreeSet<String>,
    folders: &Folders,
) -> Result<()> {
    roots.extend(
        lib.profiles
            .iter()
            .flat_map(|p| p.macro_names.values().cloned()),
    );
    roots.extend(
        lib.products
            .values()
            .flat_map(|p| p.assignments().filter_map(|a| a.name.clone())),
    );
    let drafts = std::mem::take(&mut lib.macros);
    let accepted =
        Sequence::dependency_order(drafts.iter().filter(|m| roots.contains(&m.name)), &drafts)?
            .into_iter()
            .map(|s| s.name.clone())
            .collect::<BTreeSet<_>>();
    ensure!(roots.is_subset(&accepted), doc::INVALID);
    lib.macros = drafts
        .into_iter()
        .filter(|m| accepted.contains(&m.name))
        .collect();
    lib.folders.import(folders, &lib.macros, None);
    Ok(())
}

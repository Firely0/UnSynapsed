//! Select only new macro drafts. Reused and previously saved entries, and
//! profiles which may reference them, are never candidates for removal.
use super::*;
use crate::bindings::Step;
use anyhow::ensure;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Selection {
    // None follows the complete preview, including new rows after refresh.
    chosen: Option<BTreeSet<String>>,
    // Recompute from these names after a reuse choice is changed or
    // undone, until the user explicitly edits the new selection.
    original: Option<BTreeSet<String>>,
    required: BTreeSet<String>,
    search: String,
}

impl Selection {
    pub(super) fn includes(&self, name: &str) -> bool {
        self.chosen.as_ref().is_none_or(|set| set.contains(name)) || self.required.contains(name)
    }

    pub(super) fn ready(&self) -> bool {
        self.chosen.as_ref().is_none_or(|set| !set.is_empty())
    }

    pub(super) fn redirect(&mut self, aliases: &BTreeMap<String, String>) {
        let Some(selected) = &mut self.chosen else {
            return;
        };
        let originals = self.original.get_or_insert_with(|| selected.clone());
        *selected = originals
            .iter()
            .map(|name| aliases.get(name).unwrap_or(name).clone())
            .collect();
    }

    pub(super) fn details<'a>(&self, report: &'a str) -> &'a str {
        if self.chosen.is_some() {
            // The checkboxes already show the selected count. A total for
            // the entire source would overstate what Import will save.
            report.split_once('\n').map_or("", |(_, notes)| notes)
        } else {
            report
        }
    }

    pub(super) fn refresh(&mut self, added: &[Sequence]) {
        self.required.clear();
        let Some(chosen) = &mut self.chosen else {
            return;
        };
        let names: BTreeMap<_, _> = added.iter().map(|seq| (seq.name.as_str(), seq)).collect();
        chosen.retain(|name| names.contains_key(name.as_str()));
        let mut stack: Vec<_> = chosen.iter().map(|name| names[name.as_str()]).collect();
        while let Some(seq) = stack.pop() {
            for step in &seq.steps {
                if let Step::Macro(name) = step
                    && let Some(&child) = names.get(name.as_str())
                    && self.required.insert(name.clone())
                {
                    stack.push(child);
                }
            }
        }
    }

    pub(super) fn select(&mut self, added: &[Sequence], name: &str, check: bool) {
        self.original = None;
        let selected = self
            .chosen
            .get_or_insert_with(|| added.iter().map(|s| s.name.clone()).collect());
        if check {
            selected.insert(name.to_owned());
        } else {
            selected.remove(name);
        }
        self.refresh(added);
    }

    pub(super) fn show(&mut self, ui: &mut Ui, added: &[Sequence]) {
        if added.is_empty() {
            return;
        }
        let n = added.iter().filter(|s| self.includes(&s.name)).count();
        ui.horizontal_wrapped(|ui| {
            ui.strong(trf!("{0} of {1} new macros", n, added.len()));
            if ui.link(tr("Select all")).clicked() {
                self.chosen = None;
                self.original = None;
                self.required.clear();
            }
            if ui.link(tr("Clear")).clicked() {
                self.chosen = Some(BTreeSet::new());
                self.original = None;
                self.required.clear();
            }
        });
        if added.len() > 6 || !self.search.is_empty() {
            ui.add(
                TextEdit::singleline(&mut self.search)
                    .hint_text(tr("Find a macro"))
                    .desired_width(f32::INFINITY),
            );
        }
        let search = self.search.trim().to_lowercase();
        let rows: Vec<_> = added
            .iter()
            .filter(|s| search.is_empty() || s.name.to_lowercase().contains(&search))
            .collect();
        if rows.is_empty() {
            caption(ui, tr("No matching macros."));
        }
        ScrollArea::vertical()
            .id_salt("macro-selection")
            .max_height(158.)
            .auto_shrink([false, true])
            .show_rows(ui, 23., rows.len(), |ui, range| {
                for i in range {
                    let seq = rows[i];
                    let mut checked = self.includes(&seq.name);
                    let locked = self.required.contains(&seq.name);
                    let passive = seq
                        .steps
                        .iter()
                        .filter(|event| {
                            matches!(
                                event,
                                Step::Launch { .. } | Step::RunCommand(_) | Step::LegacyMacro(_)
                            )
                        })
                        .count();
                    let label = trf!("{0} · {1} rows", seq.name, seq.steps.len());
                    let label = if passive > 0 {
                        trf!("{0} · {1} inactive", label, passive)
                    } else {
                        label
                    };
                    ui.push_id(&seq.name, |ui| {
                        ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
                        let response = ui.add_enabled(!locked, Checkbox::new(&mut checked, &label));
                        if response.changed() {
                            self.select(added, &seq.name, checked);
                        }
                        if locked {
                            response.on_disabled_hover_text(tr(
                                "Another selected macro calls this one.",
                            ));
                        } else {
                            response.on_hover_text(label);
                        }
                    });
                }
            });
        if !self.required.is_empty() {
            caption(
                ui,
                tr(
                    "Calls include the macros they need. Deselect the caller to remove a required macro.",
                ),
            );
        }
        ui.separator();
    }

    pub(super) fn apply(
        &self,
        before: &Library,
        after: &mut Library,
        report: &mut String,
    ) -> Result<()> {
        if self.chosen.is_none() {
            return Ok(());
        }
        let first = before.macros.len();
        let added = &after.macros[first..];
        let total = added.len();
        let roots = added.iter().filter(|seq| self.includes(&seq.name));
        let resolved = Sequence::dependency_order(roots, &after.macros)?;
        ensure!(!resolved.is_empty(), "Select a macro to import.");
        let existing: BTreeSet<_> = before.macros.iter().map(|seq| seq.name.as_str()).collect();
        ensure!(
            resolved
                .iter()
                .all(|seq| self.includes(&seq.name) || existing.contains(seq.name.as_str())),
            "A called macro is missing from the selection. Review the import again."
        );
        let mut selected = after.macros.split_off(first);
        selected.retain(|s| self.includes(&s.name));
        let metadata = after.folders.subset(&selected);
        after.folders.clone_from(&before.folders);
        after.folders.import(&metadata, &selected, None);
        let summary = format!(
            "{} of {total} new macros selected. Device unchanged.",
            selected.len()
        );
        if let Some(end) = report.find('\n') {
            report.replace_range(..end, &summary);
        } else {
            *report = summary;
        }
        after.macros.extend(selected);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seq(name: &str, step: Step) -> Sequence {
        Sequence {
            name: name.into(),
            steps: vec![step],
        }
    }

    #[test]
    fn a_bad_selection_preserves_the_preview_and_import_notes() {
        let before = Library::default();
        let mut after = before.clone();
        after.macros.extend([
            seq("Parent", Step::Macro("Child".into())),
            seq("Child", Step::Delay(20)),
        ]);
        let original = after.clone();
        let options = Selection {
            chosen: Some(BTreeSet::from(["Parent".into()])),
            ..Default::default()
        };
        let mut report = "2 added\nCheck key codes".to_owned();
        assert_eq!(options.details(&report), "Check key codes");
        assert!(options.apply(&before, &mut after, &mut report).is_err());
        assert!(after == original);
        assert_eq!(report, "2 added\nCheck key codes");
    }

    #[test]
    fn a_partial_import_follows_nested_calls_without_removing_old_or_reused_macros() -> Result<()> {
        let mut before = Library::default();
        before.macros.push(seq("Existing", Step::Delay(1)));
        before.folders.attach("Existing", &["Mine".into()]);
        let mut after = before.clone();
        after.macros.extend([
            seq("Child", Step::Macro("Existing".into())),
            seq("Unrelated", Step::Delay(2)),
            seq("Middle", Step::Macro("Child".into())),
            seq("Parent", Step::Macro("Middle".into())),
        ]);
        after.folders.attach("Child", &["Imported".into()]);
        after.folders.attach("Unrelated", &["Skipped".into()]);
        let mut options = Selection {
            chosen: Some(BTreeSet::new()),
            ..Default::default()
        };
        let added = &after.macros[1..];
        assert!(!options.ready());
        options.select(added, "Parent", true);
        assert!(options.ready() && options.includes("Child") && options.includes("Middle"));
        assert!(!options.includes("Unrelated"));
        options.select(added, "Parent", false);
        assert!(!options.ready() && !options.includes("Child"));
        options.select(added, "Parent", true);
        let mut report = "old summary\nimport warnings".to_owned();
        options.apply(&before, &mut after, &mut report)?;
        assert_eq!(after.macros.len(), 4);
        assert_eq!(after.macros[0], before.macros[0]);
        assert_eq!(after.folders.entries["Child"], ["Imported"]);
        assert_eq!(after.folders.entries["Existing"], ["Mine"]);
        assert!(!after.folders.entries.contains_key("Unrelated"));
        assert!(report.starts_with("3 of 4") && report.ends_with("import warnings"));
        after.folders.validate(&after.macros)?;
        Ok(())
    }
}

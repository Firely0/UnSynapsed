//! Convert the selected rows into an isolated library first. The additive
//! workspace merge then handles collisions, keypad banks and dormant names.
use super::*;
use crate::product::Profiles;
use backup::{Kind, Status};

type Names = BTreeMap<(Kind, String), String>;

fn aliases(report: &backup::Report) -> Names {
    report
        .rows
        .iter()
        .filter_map(|row| {
            let name = match &row.status {
                Status::Included => row.name.clone(),
                Status::AddAs(n) | Status::Reuse(n) => n.clone(),
                _ => return None,
            };
            Some(((row.kind, row.name.clone()), name))
        })
        .collect()
}

fn suggestion(
    game: &Title,
    profiles: &[Option<switches::Local>],
    scenes: &[Option<String>],
    names: &Names,
) -> Suggestion {
    let mut result = Suggestion {
        filename: game.filename.clone(),
        profiles: Vec::new(),
        scenes: Vec::new(),
        skipped: game.skipped,
    };
    for &i in &game.profiles {
        if let Some(mut p) = profiles.get(i).cloned().flatten()
            && let Some(name) = names.get(&(Kind::Profile(p.model), p.name.clone()))
        {
            p.name.clone_from(name);
            result.profiles.push(p);
        } else {
            result.skipped += 1;
        }
    }
    for &i in &game.scenes {
        if let Some(scene) = scenes.get(i).cloned().flatten()
            && let Some(name) = names.get(&(Kind::Scene, scene))
        {
            result.scenes.push(name.clone());
        } else {
            result.skipped += 1;
        }
    }
    result
}

fn inventory(drafts: &mut backup::Restore) {
    let report = &mut drafts.report;
    let mut add = |kind, name: &String| {
        report.rows.push(backup::Row {
            kind,
            name: name.clone(),
            status: Status::Included,
        });
    };
    for (&model, set) in &drafts.library.products {
        for name in set.entries.keys() {
            add(Kind::catalog(model), name);
            report.included.profiles += 1;
        }
    }
    for seq in &drafts.library.macros {
        add(Kind::Macro, &seq.name);
        report.included.macros += 1;
    }
    for name in drafts.studio.keys() {
        add(Kind::Scene, name);
        report.included.scenes += 1;
    }
}

fn protect_primary(data: &Value, cache: &BTreeMap<String, String>, roots: &mut BTreeSet<String>) {
    for row in data["mappings"].as_array().into_iter().flatten() {
        if standard_primary(row)
            && row["outputType"] == "macroGroup"
            && let Some(name) = row["macroGroup"]["guid"]
                .as_str()
                .and_then(|g| cache.get(g))
        {
            roots.insert(name.clone());
        }
    }
}

impl Source {
    pub fn stage(
        &self,
        destination: backup::Destination<'_>,
        cancel: impl Fn() -> bool,
    ) -> Result<Staged> {
        checkpoint(&cancel)?;
        let mut fields = FieldReview::default();
        let mut batch = Batch::new(&Library::default(), &Default::default());
        batch.fields = Some(&mut fields);
        let mut roots = BTreeSet::new();
        for row in &self.macros {
            if row.selected {
                roots.insert(row.sequence.name.clone());
            }
            if let Some(id) = &row.guid {
                batch.names.insert(id.clone(), row.sequence.name.clone());
            }
            batch.out.macros.push(row.sequence.clone());
        }
        let mut groups = BTreeMap::<u16, Vec<records::Record>>::new();
        let mut labels = BTreeMap::<u16, BTreeSet<String>>::new();
        let mut keys = Vec::new();
        for row in &self.profiles {
            if !(row.selected && row.supported) {
                keys.push(None);
                continue;
            }
            checkpoint(&cancel)?;
            // Names can repeat even between two valid records. Preserve
            // both IDs before comparing either with existing local names.
            let mut data = row.data.clone();
            data["name"] = unique(labels.entry(row.editor).or_default(), &row.name, 512)?.into();
            if PRODUCTS[&row.pid].family == "Mouse" {
                protect_primary(&data, &batch.names, &mut roots);
            }
            keys.push(Some((row.editor, row.id.clone())));
            groups.entry(row.pid).or_default().push(records::Record {
                scope: Default::default(),
                data: records::validated(data)?,
                active: false,
            });
        }
        for (pid, records) in groups {
            checkpoint(&cancel)?;
            let p = &PRODUCTS[&pid];
            ensure!(can_import(p), doc::INVALID);
            let editor = Product::catalog_editor(p.model).context(doc::INVALID)?;
            batch.links.register(editor.pid, &records);
            // The catalog normally starts a new editor with a Default
            // profile. Keep a private placeholder instead, so "Default"
            // from the source cannot be confused with an empty template.
            batch
                .out
                .products
                .entry(p.model)
                .or_insert_with(|| Profiles {
                    selected: String::new(),
                    entries: [(String::new(), Layers::default())].into(),
                    ..Default::default()
                });
            merge_catalog(p, &records, &[], &mut batch)?;
        }
        batch.out.products.retain(|_, p| {
            p.entries.remove("");
            if let Some(first) = p.entries.keys().next() {
                p.selected.clone_from(first);
                true
            } else {
                false
            }
        });
        let profiles = keys
            .into_iter()
            .map(|key| key.and_then(|(editor, id)| batch.links.staged(editor, &id)))
            .collect::<Vec<_>>();
        batch.links_done()?;
        macros::retain(&mut batch.out, roots, &self.folders)?;
        let mut drafts = backup::Restore {
            library: batch.out,
            ..Default::default()
        };
        let mut scenes = Vec::new();
        let mut used = BTreeSet::new();
        for row in &self.scenes {
            if row.selected
                && let Some(data) = &row.data
            {
                let name = unique(&mut used, &row.title, 512)?;
                scenes.push(Some(name.clone()));
                drafts.studio.insert(name, data.clone());
            } else {
                scenes.push(None);
            }
        }
        drafts.library.validate(default_route().model)?;
        inventory(&mut drafts);
        ensure!(
            !drafts.report.included.empty(),
            "No supported Synapse 3 items selected."
        );
        let merged = drafts.merge(destination, cancel)?;
        let warnings = batch.warnings;
        let names = aliases(&merged.report);
        for row in &mut fields.profiles {
            if let Some(source) = &row.destination {
                row.destination = names
                    .get(&(Kind::Profile(row.model), source.clone()))
                    .cloned();
            }
        }
        let games = self
            .games
            .iter()
            .map(|row| suggestion(row, &profiles, &scenes, &names))
            .collect();
        Ok(Staged {
            merged,
            games,
            fields,
            warnings,
        })
    }
}

//! Device profiles are nested JSON documents in the local nodes store.
//! Resolve GUIDs against the original macro records before assigning local names.
use super::{from_engine, store};
use crate::{
    bindings::{ActionKind, Binding, keycodes::keyboard_usage},
    catalog::{Product, onboard::keypad::NUMBERS},
    model::*,
    product::{Assignment, Layers},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};
mod actions;
mod effects;
mod fields;
mod installed;
mod keymaps;
mod links;
pub mod migration;
pub mod package;
mod records;
mod settings;
mod stages;
mod stand;
mod welcome;
use actions::{assignment, resolve_macro};
pub use fields::{FieldReview, ProfileReview};
pub use installed::{Installed, ProfileChoice};

/// Keep only the stores that the initial import actually read. Changing a
/// decision must never pick up a later database edit or a new device profile.
#[derive(Default)]
pub struct Snapshot {
    stores: BTreeMap<String, Store>,
    pub installed: Installed,
    pub fields: FieldReview,
}

struct Store {
    rows: Result<Vec<Value>, String>,
    warnings: Vec<String>,
}

impl Store {
    fn read(reader: Option<&mut store::Reader<'_>>, name: &str) -> Self {
        let mut warnings = vec![];
        let rows = reader
            .context("Store was not in the original preview")
            .and_then(|r| r.read(name, &mut warnings))
            .map_err(|e| format!("{e:#}"));
        Self { rows, warnings }
    }
}

impl Snapshot {
    // The database can change during evaluation, even after session.verify().
    // Publish the picker and its saved macro destinations together.
    pub(super) fn capture(
        &mut self,
        dir: &Path,
        choices: &reuse::Choices,
        mut evaluate: impl FnMut(
            &mut Self,
            &mut store::Reader<'_>,
            &reuse::Choices,
        ) -> Result<(Library, String)>,
    ) -> Result<(Library, String)> {
        let (snapshot, attempt, result) = store::capture(dir, |reader| {
            let mut snapshot = Self::default();
            let attempt = choices.for_snapshot();
            let result = evaluate(&mut snapshot, reader, &attempt);
            Ok((snapshot, attempt, result))
        })?;
        *self = snapshot;
        if result.is_ok() {
            choices.accept_snapshot(attempt);
        }
        result
    }

    pub fn preview(
        &mut self,
        dir: Option<&Path>,
        lib: &Library,
        product: Option<u16>,
        profiles: bool,
        macros: bool,
        choices: &reuse::Choices,
    ) -> Result<(Library, String)> {
        if self.stores.is_empty()
            && let Some(dir) = dir
        {
            self.capture(dir, choices, |snapshot, reader, attempt| {
                snapshot.evaluate(Some(reader), lib, product, profiles, macros, attempt)
            })
        } else {
            self.evaluate(None, lib, product, profiles, macros, choices)
        }
    }

    fn evaluate(
        &mut self,
        mut reader: Option<&mut store::Reader<'_>>,
        lib: &Library,
        product: Option<u16>,
        profiles: bool,
        macros: bool,
        choices: &reuse::Choices,
    ) -> Result<(Library, String)> {
        let scopes = self.installed.scopes();
        let mut unavailable = None;
        let read = |name: &str, notes: &mut Vec<String>| {
            let store = self
                .stores
                .entry(name.into())
                .or_insert_with(|| Store::read(reader.as_deref_mut(), name));
            notes.extend(store.warnings.iter().cloned());
            let mut rows = match &store.rows {
                Ok(rows) => rows.clone(),
                // The device picker and profiles-only review must first
                // discover every assignment, including unavailable ones.
                Err(error) if name == "macros" && (product.is_some() || profiles && !macros) => {
                    let message = format!("Could not read macros · {error}");
                    notes.push(message.clone());
                    unavailable = Some(message);
                    return Ok(Vec::new());
                }
                Err(error) => return Err(anyhow::Error::msg(error.clone())),
            };
            if let Some(scopes) = &scopes {
                rows.retain(|row| {
                    let Some(path) = row["path"].as_str() else {
                        return true;
                    };
                    let root = match name {
                        "nodes" => path.rsplit_once("/devices/"),
                        "editorProfiles" => path
                            .rsplit_once("/macro/editorProfiles")
                            .filter(|(root, _)| !root.is_empty()),
                        _ => None,
                    };
                    root.is_none_or(|(root, _)| scopes.contains(root))
                });
            }
            Ok(rows)
        };
        self.fields = FieldReview::default();
        let review = (&mut self.installed, &mut self.fields);
        let result = if let Some(pid) = product {
            let p = crate::catalog::PRODUCTS
                .get(&pid)
                .context("Unknown device")?;
            selected_buttons(p, lib, choices, Some(review), read)
        } else {
            welcome::stage_selected(
                lib,
                profiles,
                macros,
                choices,
                profiles.then_some(review),
                read,
            )
        };
        if let Some(message) = unavailable
            && self.installed.needs_macros()
        {
            // Never commit a partial catalog draft. Keep the picker and the
            // original snapshot so the user can explicitly omit its references.
            result?;
            ensure!(!self.installed.is_empty(), "{message}");
            self.fields = FieldReview::default();
            return Ok((lib.clone(), message));
        }
        // An initially rejected strict profile can become valid after
        // omitting just one assignment. Its remaining macros still need
        // folder metadata from the same read, never a later database.
        if result.is_ok()
            && reader.is_some()
            && !self.installed.is_empty()
            && self
                .stores
                .get("macros")
                .is_some_and(|s| s.rows.as_ref().is_ok_and(|r| !r.is_empty()))
        {
            self.stores
                .entry("editorProfiles".into())
                .or_insert_with(|| Store::read(reader, "editorProfiles"));
        }
        result
    }
}

/// Only offer profile migration for a registered editor or a captured
/// settings schema. An empty Synapse profile stub is not a device editor.
pub fn can_import(p: &Product) -> bool {
    !p.dedicated()
        && !p.controller_mode_only()
        && Product::catalog_editor(p.model).is_some()
        && (p.can_assign() || settings::supported(p))
}

/// Non-interactive import keeps the same destination names as the desktop
/// review, without enabling partial selection or reading standalone macros.
/// Transport aliases share the primary PID, even when their HID capabilities differ.
pub fn import_selected(
    dir: &Path,
    product: Option<&Product>,
    lib: &Library,
    choices: &reuse::Choices,
) -> Result<(Library, String)> {
    if let Some(p) = product {
        ensure!(can_import(p), "No supported profile fields for this device");
    }
    store::capture(dir, |reader| match product {
        Some(p) => selected_buttons(p, lib, choices, None, |key, notes| reader.read(key, notes)),
        None => welcome::stage_selected(lib, true, false, choices, None, |key, notes| {
            reader.read(key, notes)
        }),
    })
}

fn selected_buttons(
    p: &Product,
    lib: &Library,
    choices: &reuse::Choices,
    review: Option<(&mut Installed, &mut FieldReview)>,
    mut read: impl FnMut(&str, &mut Vec<String>) -> Result<Vec<Value>>,
) -> Result<(Library, String)> {
    ensure!(can_import(p), "No supported profile fields for this device");
    let mut warnings = Vec::new();
    let docs = read("nodes", &mut warnings)?;
    let editor = crate::profile_file::backup::catalog_pid(p.model);
    let target = format!("/devices/{}/profiles/", records::source(&docs, editor));
    let needs_macros = p.model != stand::MODEL
        && review.as_ref().is_none_or(|(list, _)| list.needs_macros())
        && docs.iter().any(|doc| {
            doc["path"]
                .as_str()
                .is_some_and(|path| path.contains(&target))
                && doc["common"]["body"]
                    .as_str()
                    .is_some_and(|s| s.contains("macroGroup"))
        });
    let macros = if needs_macros {
        read("macros", &mut warnings)?
    } else {
        vec![]
    };
    let mut batch = Batch::new(lib, choices);
    batch.warnings = warnings;
    (batch.installed, batch.fields) = review.unzip();
    stage_buttons(p, lib, &docs, &macros, batch, |notes| {
        read("editorProfiles", notes)
    })
}

// Synapse middleware names these switches HPAD/SPAD, even though both
// panels can report the same KeyInput usage. Resolve the plate before
// applying the older KEY_* heuristics. Never infer it from the output.
fn input_identity<'a>(
    model: u16,
    row: &'a Value,
    panel: Option<&'a str>,
) -> Option<(&'a str, Option<&'a str>)> {
    let id = row["inputID"].as_str()?;
    let (position, count, expected) = if let Some(pos) = id.strip_prefix("HPAD_NUM_") {
        match model {
            0x50 | 0x67 | 0x93 => (pos, 7, "7ButtonSide"),
            0x8f | 0xa7 | WIRED => (pos, 6, "6ButtonSide"),
            _ => return None,
        }
    } else if let Some(pos) = id.strip_prefix("SPAD_NUM_") {
        match model {
            0x53 | 0x67 | 0x8d | 0x8f | 0x93 | 0x96 | 0xa7 | 0xb4 | WIRED => {
                (pos, 12, "12ButtonSide")
            }
            _ => return None,
        }
    } else {
        return Some((
            match id {
                "KEY_HYPHEN" | "KEY_MINUS" => "KEY_HYPEN",
                _ => id,
            },
            panel,
        ));
    };
    let index = position.parse::<usize>().ok()?;
    if index > count
        || index.to_string() != position
        || panel.is_some_and(|name| name != expected)
        || row.get("inputType").is_some_and(|kind| kind != "KeyInput")
    {
        return None;
    }
    let (key, usage, _) = NUMBERS[index.checked_sub(1)?];
    if let Some(input) = row.get("keyInput") {
        let number = |v: &Value| v.as_u64().or_else(|| v.as_str()?.parse().ok());
        if number(&input["pageID"]) != Some(7) || number(&input["HID"]) != Some(usage.into()) {
            return None;
        }
    }
    Some((key, Some(expected)))
}

// A key such as KEY_1 can occur on several interchangeable panels. Match
// the panel by its actual switch count, and reject ambiguous unqualified IDs.
fn input_for<'a>(p: &'a Product, row: &Value, panel: Option<&str>) -> Option<(usize, &'a str)> {
    let layer = match row.get("isHyperShift") {
        None => 0,
        Some(v) => usize::from(v.as_bool()?),
    };
    let (id, panel) = input_identity(p.model, row, panel)?;
    let buttons = &p.layout().buttons;
    let panel = panel.or_else(|| {
        if p.family != "Mouse" || !id.starts_with("KEY_") {
            return None;
        }
        // Only resolve an unscoped number on an interchangeable layout.
        // Fixed panels and keyboards keep their normal input lookup.
        let small = buttons.iter().filter(|b| b.view == "Side view 2").count();
        if matches!(small, 6 | 7)
            && buttons.iter().filter(|b| b.view == "Side view 3").count() == 12
        {
            actions::legacy_panel(row, small)
        } else {
            None
        }
    });
    // The mouse middleware drops "Repeat" from the physical tilt switch
    // in some profiles. It still matters on the output (single vs turbo).
    let alias = match (p.family, id) {
        ("Mouse", "ScrollLeft") => Some("RepeatScrollLeft"),
        ("Mouse", "ScrollRight") => Some("RepeatScrollRight"),
        ("Mouse", "RepeatScrollLeft") => Some("ScrollLeft"),
        ("Mouse", "RepeatScrollRight") => Some("ScrollRight"),
        _ => None,
    };
    let mut candidates = buttons.iter().filter(|b| {
        (b.input == id || Some(b.input.as_str()) == alias)
            && panel.is_none_or(|panel| {
                b.view.starts_with("Side view ")
                    && panel
                        == format!(
                            "{}ButtonSide",
                            buttons.iter().filter(|other| other.view == b.view).count()
                        )
            })
    });
    let input = candidates.next()?;
    ((input.layer_editable(p, layer == 1) || crate::product::function_row::alternate(p, input))
        && input.input != "LeftClick"
        && candidates.next().is_none())
    .then_some((layer, &input.id))
}

// One staged library and one GUID cache per import, even across models.
struct Batch<'a> {
    out: Library,
    profile_scopes: BTreeSet<Arc<str>>,
    intake: records::Intake,
    links: links::Index,
    session: reuse::Session,
    names: BTreeMap<String, String>,
    accepted: usize,
    added: usize,
    warnings: Vec<String>,
    renamed: Vec<String>,
    installed: Option<&'a mut Installed>,
    fields: Option<&'a mut FieldReview>,
}

impl Batch<'_> {
    fn links_done(&mut self) -> Result<()> {
        std::mem::take(&mut self.links).finish(&mut self.out, &mut self.warnings)
    }

    fn records(
        &mut self,
        editor: u16,
        docs: &[Value],
        macros: &[Value],
    ) -> Result<Vec<records::Record>> {
        let mut records = records::read(
            docs,
            records::source(docs, editor),
            &mut self.warnings,
            &mut self.intake,
        )?;
        self.links.register(editor, &records);
        if let Some(installed) = &mut self.installed {
            installed.filter(editor, &mut records, macros);
        }
        self.profile_scopes
            .extend(records.iter().map(|r| r.scope.clone()));
        Ok(records)
    }

    // Profiles can import their own macro dependencies before the user imports
    // the rest of the library. Copy folder metadata on that first import only.
    fn place_new_macros(
        &mut self,
        lib: &Library,
        all_named: bool,
        read: impl FnOnce(&mut Vec<String>) -> Result<Vec<Value>>,
    ) {
        let new = &self.out.macros[lib.macros.len()..];
        if new.is_empty() || self.names.is_empty() {
            return;
        }
        let added = new
            .iter()
            .map(|m| m.name.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let ids = self
            .names
            .iter()
            .filter(|(_, name)| added.contains(name.as_str()))
            .map(|(id, name)| (id.clone(), name.clone()))
            .collect::<BTreeMap<_, _>>();
        if ids.is_empty() {
            return;
        }
        match read(&mut self.warnings).and_then(|mut rows| {
            if !all_named {
                // The first preview has no account choices yet. Only copy
                // metadata from the selected profile roots or the shared
                // legacy tree, even when another account uses the same GUID.
                rows.retain(|row| {
                    row["path"]
                        .as_str()
                        .and_then(|p| p.rsplit_once("/macro/editorProfiles"))
                        .is_some_and(|(root, _)| {
                            root.is_empty() || self.profile_scopes.contains(root)
                        })
                });
            }
            super::folders::collect(&rows, &ids)
        }) {
            Ok(folders) => self.out.folders.import(&folders, new, None),
            Err(e) => self
                .warnings
                .push(format!("Could not load macro folders · {e:#}")),
        }
    }

    fn new(lib: &Library, choices: &reuse::Choices) -> Self {
        Self {
            out: lib.clone(),
            profile_scopes: BTreeSet::new(),
            intake: records::Intake::default(),
            links: links::Index::new(lib),
            session: reuse::Session::new(choices, lib.macros.len()),
            names: BTreeMap::new(),
            accepted: 0,
            added: 0,
            warnings: Vec::new(),
            renamed: Vec::new(),
            installed: None,
            fields: None,
        }
    }
}

#[derive(Default)]
struct CatalogSummary {
    found: usize,
    added: usize,
    imported: usize,
    skipped: usize,
    settings_added: usize,
    preferences_added: usize,
    omitted: usize,
}

#[cfg(test)]
fn convert_buttons(
    p: &Product,
    lib: &Library,
    docs: &[Value],
    macros: &[Value],
) -> Result<(Library, String)> {
    stage_buttons(
        p,
        lib,
        docs,
        macros,
        Batch::new(lib, &Default::default()),
        |_| Ok(Vec::new()),
    )
}

fn stage_buttons(
    p: &Product,
    lib: &Library,
    docs: &[Value],
    macros: &[Value],
    mut batch: Batch,
    folders: impl FnOnce(&mut Vec<String>) -> Result<Vec<Value>>,
) -> Result<(Library, String)> {
    let CatalogSummary {
        found,
        added,
        imported,
        skipped,
        settings_added,
        preferences_added,
        omitted,
    } = merge_buttons(p, docs, macros, &mut batch)?;
    batch.links_done()?;
    batch.session.verify()?;
    ensure!(
        found > 0,
        "No readable Razer profiles for {}. {}",
        p.name,
        batch.warnings.join("\n")
    );
    batch.place_new_macros(lib, false, folders);
    let new_macros = batch.out.macros.len() - lib.macros.len();
    let notes = records::summary(&batch.warnings);
    Ok((
        batch.out,
        format!(
            "{found} profiles checked · {added} new profiles · {new_macros} new macros\n{imported} button assignments · {skipped} unsupported, missing or duplicate assignments skipped.\n{settings_added} new connection settings · {preferences_added} new local preferences · {omitted} invalid or unsupported setting values skipped. Device unchanged.{notes}"
        ),
    ))
}

fn merge_buttons(
    p: &Product,
    docs: &[Value],
    macros: &[Value],
    batch: &mut Batch,
) -> Result<CatalogSummary> {
    let editor = crate::profile_file::backup::catalog_pid(p.model);
    let records = batch.records(editor, docs, macros)?;
    merge_catalog(p, &records, macros, batch)
}

// The profile picker and the importer must agree on the active assignment.
// Never collapse an unsupported two-action analog key into its first action.
fn catalog_action(row: &Value) -> Option<&Value> {
    if row["inputType"] != "AnalogInput" || row.get("mapping").is_none() {
        return Some(row);
    }
    match row["mapping"].as_array()?.as_slice() {
        [first] => Some(first),
        [first, second] if second["outputType"] == "defaultGroup" => Some(first),
        _ => None,
    }
}

fn standard_primary(row: &Value) -> bool {
    row["inputID"] == "LeftClick" && row.get("isHyperShift").is_none_or(|v| v == false)
}

// Keep a usable macro in the library even for a profiles-only import.
// A missing macro on this one reserved switch must not invalidate the
// remaining (independently checked) assignments.
fn protected_click(
    row: &Value,
    macros: &[Value],
    names: &mut BTreeMap<String, String>,
    out: &mut Library,
    session: &mut reuse::Session,
) -> &'static str {
    if row["outputType"] == "macroGroup" {
        if let Some(id) = row["macroGroup"]["guid"]
            .as_str()
            .filter(|id| !id.is_empty())
            && resolve_macro(id, None, macros, names, out, session).is_ok()
        {
            return "Left click kept. The macro is available in the library.";
        }
        return "Left click kept. Its macro could not be imported.";
    }
    "Primary click is protected"
}

// Reserve the incoming labels before assigning any numbered copies. Even
// identical settings can represent independent switch or game targets.
// Same-named records can still reuse an equivalent destination.
#[derive(Default)]
struct Names(BTreeMap<String, String>);

impl Names {
    fn claim(&mut self, source: &str, destination: &str) {
        self.0.insert(destination.to_owned(), source.to_owned());
    }

    fn available(&self, source: &str, destination: &str) -> bool {
        self.0.get(destination).is_none_or(|owner| owner == source)
    }

    fn candidates<'a>(
        &'a self,
        source: &'a str,
        base: &'a str,
    ) -> impl Iterator<Item = String> + 'a {
        // A generated keypad label can contain both the profile and the
        // map name. Every resulting name must fit a later portable export.
        std::iter::once(base[..base.floor_char_boundary(512)].to_owned())
            .chain((2..).map(move |n| crate::profile_file::numbered(base, n)))
            .filter(move |name| self.available(source, name))
    }
}

fn merge_catalog(
    p: &Product,
    records: &[records::Record],
    macros: &[Value],
    batch: &mut Batch,
) -> Result<CatalogSummary> {
    let first_import = !batch.out.products.contains_key(&p.model);
    // Keep the shared storage key out of switch and suggestion identities.
    let editor = Product::catalog_editor(p.model)
        .context("No supported profile fields for this device")?
        .pid;
    let mut totals = CatalogSummary::default();
    let mut warnings = Vec::new();
    let mut names = Names::default();
    let mut groups = Vec::new();
    for record in records {
        let mut views = Vec::new();
        keymaps::collect(p, record, &mut views, &mut warnings);
        for view in &views {
            names.claim(&view.name, &view.name);
        }
        groups.push(views);
    }
    for views in groups {
        let mut ready =
            prepare_record(p, editor, views, macros, batch, &mut totals, &mut warnings)?;
        if ready.is_empty() {
            continue;
        }
        let profiles = batch.out.products.entry(p.model).or_default();
        keymaps::resolve(
            profiles,
            &mut ready,
            &mut totals,
            &mut warnings,
            batch.fields.as_deref_mut(),
            |name, row| {
                names.available(&row.view.name, name)
                    && batch.links.compatible(editor, name, &row.switches)
            },
        )?;
        for keymaps::Prepared {
            view,
            settings,
            layers,
            switches,
            reuse,
            review,
            ..
        } in ready
        {
            let name = view.name.as_str();
            let (candidate, new, hardware, local) = if let Some(existing) = reuse {
                (existing, false, 0, 0)
            } else {
                settings.merge_with(profiles, name, layers, &names, |candidate| {
                    batch.links.compatible(editor, candidate, &switches)
                })
            };
            names.claim(name, &candidate);
            batch
                .links
                .accept(view.record, editor, &candidate, view.primary, switches);
            if let (Some(i), Some(fields)) = (review, batch.fields.as_deref_mut()) {
                fields.profiles[i].destination = Some(candidate.clone());
            }
            batch.accepted += 1;
            if candidate != name {
                batch
                    .renamed
                    .push(format!("{} profile · {name} → {candidate}", p.name));
            }
            if view.primary && view.record.active && first_import {
                profiles.selected = candidate;
            }
            totals.added += usize::from(new);
            totals.settings_added += hardware;
            totals.preferences_added += local;
            ensure!(profiles.validate(), "Invalid imported button profile");
        }
    }
    batch.added += totals.added;
    batch.warnings.extend(warnings);
    Ok(totals)
}

fn prepare_record<'a>(
    p: &Product,
    editor: u16,
    views: Vec<keymaps::View<'a>>,
    macros: &[Value],
    batch: &mut Batch,
    totals: &mut CatalogSummary,
    warnings: &mut Vec<String>,
) -> Result<Vec<keymaps::Prepared<'a>>> {
    let out = &mut batch.out;
    let mut ready = Vec::new();
    for view in views {
        let data = &view.record.data;
        let name = view.name.as_str();
        totals.found += 1;
        let mut groups = Vec::new();
        if let Some(rows) = view.map.and_then(|m| m["mappings"].as_array()) {
            groups.push((None, rows, true));
        }
        if !data["mappings"].is_null() {
            groups.push((
                None,
                data["mappings"].as_array().context("Invalid button list")?,
                false,
            ));
        }
        if !data["sidePanelMappings"].is_null() {
            for (panel, rows) in data["sidePanelMappings"]
                .as_object()
                .context("Invalid panel index")?
            {
                groups.push((
                    Some(panel.as_str()),
                    rows.as_array().context("Invalid panel list")?,
                    false,
                ));
            }
        }
        let mut layers = Layers::default();
        let mut switches = links::Draft::new(data);
        let before = totals.skipped;
        let imported = totals.imported;
        let mut mapped = false;
        let (mut settings, boss_action, custom) = settings::Settings::draft(p, data, view.map);
        if p.model == stand::MODEL && view.primary {
            let (notes, omitted) = stand::preview(data, name, &mut settings);
            warnings.extend(notes);
            totals.omitted += omitted;
        }
        settings.fan_notes(name, warnings);
        if let Some(note) = settings.polling_note(data) {
            warnings.push(format!("{name} · {note}"));
        }
        use crate::product::boss;
        let mut strokes = crate::game_keys::depth::Mappings::default();
        let member = view.membership();
        let customized = custom || member.is_some();
        for (panel, rows, from_map) in groups {
            if !from_map && !view.primary && !mapped && !customized {
                break;
            }
            for row in rows {
                if p.model == stand::MODEL
                    && panel.is_none()
                    && !from_map
                    && stand::side(row).is_some()
                {
                    // Handled alongside the root automation list. Stand
                    // sensors are never ordinary keyboard/macro buttons.
                    continue;
                }
                if panel.is_none() && settings::audio_mapping(p, row).is_some() {
                    // These configure the headset itself. Import their
                    // device-specific settings once below.
                    continue;
                }
                let action_row = catalog_action(row);
                if p.family == "Mouse" && panel.is_none() && standard_primary(row) {
                    let note = protected_click(
                        action_row.unwrap_or(row),
                        macros,
                        &mut batch.names,
                        out,
                        &mut batch.session,
                    );
                    warnings.push(format!("{name} · {note}"));
                    totals.skipped += 1;
                    continue;
                }
                if let Some((layer, key)) = input_for(p, row, panel)
                    && switches.has(key, layer)
                {
                    warnings.push(format!("{name} · skipped repeated button {key}"));
                    totals.skipped += 1;
                    continue;
                }
                if action_row.is_some_and(|a| {
                    row["inputType"] == "AnalogInput"
                        && (a["outputType"] == "defaultGroup"
                            || a["outputType"] == "keyboardGroup"
                                && a["keyboardGroup"].as_object().is_some_and(|g| g.is_empty()))
                }) && input_for(p, row, panel).is_some()
                {
                    continue;
                }
                if let Some(act) = boss_action
                    && let Some((1, id)) = input_for(p, row, panel)
                    && boss::BUTTONS.contains(&id)
                    && row["mouseGroup"]["mouseAssignment"] == "BossKey"
                    && !layers[1].contains_key(id)
                {
                    settings.local.insert(
                        boss::Action::key(),
                        crate::product::Preference::Choice(act.label().into()),
                    );
                    if let Some(binding) = act.shortcut() {
                        settings.local.insert(
                            boss::marker(id),
                            crate::product::Preference::BossKey(binding.clone()),
                        );
                        layers[1].insert(
                            id.into(),
                            crate::product::Assignment {
                                binding,
                                name: None,
                            },
                        );
                        totals.imported += 1;
                    } else {
                        // No imported address or link can be approved by this path.
                        warnings.push(format!("{name} · choose a local website for Boss Key"));
                        totals.skipped += 1;
                    }
                    continue;
                }
                if from_map
                    && member.is_some()
                    && let Some((0, id)) = input_for(p, row, panel)
                    && !layers[0].contains_key(id)
                    && !strokes.0.contains_key(id)
                    && let Some(a) = action_row.and_then(|a| view.navigation(p, id, a))
                {
                    layers[0].insert(id.to_owned(), a);
                    mapped = true;
                    totals.imported += 1;
                    continue;
                }
                if let Some((layer, id)) = input_for(p, row, panel)
                    && crate::bindings::combined::supported(p.model)
                {
                    let key = crate::bindings::combined::Combined::key(id, layer == 1);
                    if settings.local.contains_key(&key) {
                        totals.skipped += 1;
                        warnings.push(format!("{name} · skipped repeated button {id}"));
                        continue;
                    }
                    if let Some(c) = action_row.and_then(actions::combined)
                        && !layers[layer].contains_key(id)
                        && crate::product::defaults::menu(p.model, id)
                            .is_some_and(|m| m.has("KEYBOARD_FUNCTION") && m.has("MOUSE_FUNCTION"))
                    {
                        settings
                            .local
                            .insert(key, crate::product::Preference::Combined(c));
                        totals.imported += 1;
                        warnings.push(format!(
                            "{name} · review the combined action for {id} in Customize before use"
                        ));
                        mapped |= from_map;
                        continue;
                    }
                }
                if let Some((layer, id)) = input_for(p, row, panel)
                    && let Some(a) = action_row
                    && a["outputType"] == "perfect180Group"
                    && !layers[layer].contains_key(id)
                    && let Some(turn) = settings.turn(p, id, layer == 1, &a["perfect180Group"])
                {
                    layers[layer].insert(id.to_owned(), turn);
                    totals.imported += 1;
                    mapped |= from_map;
                    continue;
                }
                if let Some((0, id)) = input_for(p, row, panel)
                    && !layers[0].contains_key(id)
                    && !strokes.0.contains_key(id)
                    && let Some(d) = match action_row {
                        Some(a) => depth_action(p, id, a, &strokes),
                        None => stages::import(p, id, row, &strokes),
                    }
                {
                    strokes.0.insert(id.to_owned(), d);
                    mapped |= from_map;
                    totals.imported += 1;
                    continue;
                }
                if let Some((layer, key)) = input_for(p, row, panel)
                    && (layer != 0 || !strokes.0.contains_key(key))
                    && let Some(action_row) = action_row
                    && !layers[layer].contains_key(key)
                {
                    if let Some(reference) = links::reference(editor, action_row) {
                        switches
                            .buttons
                            .insert(links::Draft::catalog(key, layer), reference);
                        mapped |= from_map;
                        continue;
                    }
                    let action = assignment(
                        p,
                        action_row,
                        |binding| {
                            crate::product::defaults::allows_extra(p, key, layer == 1, binding)
                        },
                        macros,
                        &mut batch.names,
                        out,
                        &mut batch.session,
                    );
                    match action {
                        Ok(action) => {
                            let id = row["inputID"].as_str().unwrap_or(key);
                            if let Some(note) =
                                actions::default_notice(action_row, &action.binding, id)
                            {
                                warnings.push(format!("{name} · {note}"));
                            }
                            layers[layer].insert(key.into(), action);
                            mapped |= from_map;
                            totals.imported += 1;
                        }
                        Err(error) => {
                            warnings.push(format!(
                                "{name} · skipped button {} · {error:#}",
                                row["inputID"]
                            ));
                            totals.skipped += 1;
                        }
                    }
                } else {
                    warnings.push(format!("{name} · skipped button {}", row["inputID"]));
                    totals.skipped += 1;
                }
            }
        }
        settings.strokes(strokes);
        if !view.primary && !mapped && !customized {
            totals.omitted += settings.skipped;
            continue;
        }
        totals.omitted += settings.skipped;
        if settings.empty_headset_gestures {
            warnings.push(format!("{name} · empty headset button list. Review all three disabled presses before applying."));
        }
        if settings.skipped > 0 {
            warnings.push(format!("{name} · skipped {} settings", settings.skipped));
        }
        let review = batch.fields.as_deref_mut().and_then(|fields| {
            let index = fields.profiles.len();
            fields.catalog(
                p,
                &view,
                totals.imported - imported,
                totals.skipped - before,
            )?;
            Some(index)
        });
        if !p.can_assign() && settings.is_empty() {
            warnings.push(format!("Skipped {name} · no recognized profile settings"));
            continue;
        }
        if (totals.skipped != before || settings.skipped > 0)
            && layers.iter().all(BTreeMap::is_empty)
            && settings.is_empty()
            && switches.buttons.is_empty()
        {
            continue;
        }
        ready.push(keymaps::Prepared {
            view,
            settings,
            layers,
            switches,
            member,
            reuse: None,
            review,
        });
    }
    Ok(ready)
}

fn merge_dedicated(docs: &[Value], macros: &[Value], batch: &mut Batch) -> Result<(usize, usize)> {
    let mut devices = 0;
    let mut bindings = 0;
    for (pid, target) in [(WIRED, Target::Mouse), (DOCK, Target::Dock)] {
        let records = batch.records(pid, docs, macros)?;
        let before = batch.accepted;
        bindings += merge_target(pid, target, &records, macros, batch);
        devices += usize::from(batch.accepted > before);
    }
    Ok((devices, bindings))
}
fn merge_target(
    pid: u16,
    target: Target,
    records: &[records::Record],
    macros: &[Value],
    batch: &mut Batch,
) -> usize {
    let out = &mut batch.out;
    let original = out.profiles.len();
    let first_import = !out.profiles.iter().any(|old| old.target == target);
    let mut bindings = 0;
    let mut warnings = Vec::new();
    let mut names = Names::default();
    for record in records {
        if let Some(name) = record.data["name"].as_str() {
            names.claim(name, name);
        }
    }
    for record in records {
        // Reject a bad profile as a unit. Never overwrite an unresolved
        // macro key with a default digit, or leave orphan macros behind.
        let old_count = out.macros.len();
        let checkpoint = batch.session.checkpoint();
        let mut resolved = BTreeMap::new();
        let mut notes = Vec::new();
        let mut primary = None;
        let mut switches = links::Draft::new(&record.data);
        let parsed = (|| -> Result<Profile> {
            let mut p = parse_with_switches(&record.data, target, &mut notes, &mut switches)?;
            for value in p.macro_names.values_mut() {
                *value = match batch.names.get(value) {
                    Some(name) => name.clone(),
                    None => {
                        resolve_macro(value, None, macros, &mut resolved, out, &mut batch.session)?
                    }
                };
            }
            for row in record.data["mappings"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(
                    record.data["sidePanelMappings"]
                        .as_object()
                        .into_iter()
                        .flat_map(|m| m.values())
                        .filter_map(Value::as_array)
                        .flatten(),
                )
            {
                if target == Target::Mouse && standard_primary(row) {
                    ensure!(primary.replace(row).is_none(), "Duplicate button");
                    continue;
                }
                if row["outputType"] == "macroGroup"
                    && let Some(expected) = actions::playback_layout(&row["macroGroup"])
                    && let Some(guid) = row["macroGroup"]["guid"].as_str()
                    && let Some(name) = resolved.get(guid).or_else(|| batch.names.get(guid))
                {
                    actions::check_playback(expected, name, out)?;
                }
            }
            p.validate(route(DOCK))?;
            if let Err(e) = p.device_keys_ready() {
                notes.push(e.to_string());
            }
            Ok(p)
        })();
        let mut p = match parsed {
            Ok(p) => p,
            Err(e) => {
                // Resolution imports delay modes immediately, including for
                // nested calls. A later accepted profile can reuse these names.
                for m in out.macros.drain(old_count..) {
                    out.folders.delay_modes.remove(&m.name);
                }
                batch.session.rollback(checkpoint);
                if let Some(review) = batch.fields.as_deref_mut() {
                    review.dedicated(pid, target, &record.data, None);
                }
                warnings.push(format!("Skipped {} · {e:#}", record.data["name"]));
                continue;
            }
        };
        batch.names.extend(resolved);
        if let Some(row) = primary {
            notes.push(
                protected_click(row, macros, &mut batch.names, out, &mut batch.session).into(),
            );
        }
        for note in notes {
            warnings.push(format!("{} · {note}", p.name));
        }
        batch.accepted += 1;
        bindings += p.macro_names.len();
        let source = p.name.clone();
        p.disambiguate_import();
        let base = std::mem::take(&mut p.name);
        for candidate in names.candidates(&source, &base) {
            p.name = candidate;
            let Some(other) = out
                .profiles
                .iter()
                .find(|other| other.target == target && other.name == p.name)
            else {
                break;
            };
            let compatible = batch.links.compatible(pid, &p.name, &switches);
            if other == &p && compatible {
                break;
            }
            if compatible
                && !p.has_tracking
                && record.data["calibration"].get("smartTracking").is_none()
            {
                // Smart Tracking can live in the device's shared settings
                // and be absent from a profile exported by Synapse.
                let mut inherited = p.clone();
                inherited.has_tracking = other.has_tracking;
                inherited.tracking.clone_from(&other.tracking);
                inherited.tracking_standard = other.tracking_standard;
                inherited.tracking_asym = other.tracking_asym;
                if &inherited == other {
                    p = inherited;
                    break;
                }
            }
        }
        names.claim(&source, &p.name);
        if source != p.name {
            batch
                .renamed
                .push(format!("{pid:04X} profile · {source} → {}", p.name));
        }
        if record.active && first_import {
            out.selected.entry(target).or_insert_with(|| p.name.clone());
        }
        if let Some(review) = batch.fields.as_deref_mut() {
            review.dedicated(pid, target, &record.data, Some(&p));
        }
        batch.links.accept(record, pid, &p.name, true, switches);
        if !out.profiles.contains(&p) {
            out.profiles.push(p);
        }
    }
    batch.added += out.profiles.len() - original;
    batch.warnings.extend(warnings);
    bindings
}

fn split_axes(table: &Value, count: usize) -> Vec<bool> {
    let mut flags: Vec<_> = (0..count)
        .map(|i| table["stages"][i]["independent"] == true)
        .collect();
    while flags.last() == Some(&false) {
        flags.pop();
    }
    flags
}

fn num<T: TryFrom<u64>>(v: &Value) -> Result<T> {
    v.as_u64()
        .and_then(|n| T::try_from(n).ok())
        .context("Missing or out-of-range number")
}
#[cfg(test)]
fn parse(data: &Value, target: Target) -> Result<Profile> {
    parse_record(data, target, &mut Vec::new())
}

#[cfg(test)]
fn parse_record(data: &Value, target: Target, notes: &mut Vec<String>) -> Result<Profile> {
    parse_with_switches(data, target, notes, &mut links::Draft::new(data))
}

fn parse_with_switches(
    data: &Value,
    target: Target,
    notes: &mut Vec<String>,
    switches: &mut links::Draft,
) -> Result<Profile> {
    let name = data["name"].as_str().context("Unnamed profile")?;
    ensure!(
        !name.trim().is_empty() && name.len() <= 512,
        "Invalid profile name"
    );
    let mut p = Profile {
        name: name.into(),
        target,
        ..Default::default()
    };
    match effects::light(data, target) {
        Ok(light) if target == Target::Dock => {
            p.lights.insert(15, light);
        }
        Ok(light) => {
            for &(zone, _) in route(DOCK).model.zones {
                p.lights.insert(zone, light);
            }
        }
        Err(e) if target == Target::Mouse => notes.push(format!("Skipped lighting · {e:#}")),
        Err(e) => return Err(e),
    }
    let idle = &data["switchOffLighting"];
    let dim = &data["smartDimming"];
    p.options = LightOptions {
        display: idle["isDisplayOn"] == true,
        // Requesting a delay from the host power manager is a local opt-in.
        sleep_off: false,
        idle: idle["isIdleEnabled"] == true,
        minutes: num(&idle["idleMinutes"]).unwrap_or(1),
        dim: dim["isEnabled"] == true,
        percent: match dim["value"].as_u64() {
            Some(25) => 1,
            Some(50) => 2,
            _ => 0,
        },
    };
    if target == Target::Dock {
        return Ok(p);
    }
    let stages = &data["dpiStages"];
    let count: usize = num(&stages["count"])?;
    ensure!((1..=5).contains(&count), "Invalid DPI stage count");
    p.stages = stages["stages"]
        .as_array()
        .context("Missing DPI stages")?
        .iter()
        .take(count)
        .map(|s| Ok([num(&s["x"])?, num(&s["y"])?]))
        .collect::<Result<_>>()?;
    ensure!(p.stages.len() == count, "Missing DPI stage");
    p.split_xy = split_axes(stages, count);
    if stages["enable"] == false {
        let dpi = &data["dpi"];
        let x = num(dpi.get("x").unwrap_or(&dpi["X"]))?;
        let y = num(dpi.get("y").unwrap_or(&dpi["Y"]))?;
        p.disabled_stages = std::mem::replace(&mut p.stages, vec![[x, y]]);
        p.disabled_active = stages["active"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (1..=count).contains(n))
            .map(|n| n - 1);
        p.active = 0;
    } else {
        p.active = num::<usize>(&stages["active"])?
            .checked_sub(1)
            .context("Invalid active DPI stage")?;
    }
    p.hz = num(data
        .get("pollingRateWireless")
        .unwrap_or(&data["pollingRate"]))?;
    match settings::polling_state(data) {
        Ok(Some(on)) => {
            p.smart = on;
            if on {
                notes.push(settings::POLLING_ON.into());
            }
        }
        Ok(None) => p.smart = false,
        Err(e) => {
            p.smart = false;
            notes.push(e.to_string());
        }
    }
    p.game_hz = data["inGamePollingRate"]
        .get("wireless")
        .map(num::<u16>)
        .transpose()?
        .unwrap_or(p.hz);
    if let Some(rate) = data.get("pollingRate") {
        let wired = num::<u16>(rate)?;
        let game = data["inGamePollingRate"]
            .get("wired")
            .map(num::<u16>)
            .transpose()?
            .unwrap_or(wired);
        p.wired_rates = Some([wired, game]);
    }
    p.low = num(&data["lowPowerMode"])?;
    if let Some(time) = data.get("powerSavingValue") {
        p.sleep = num::<u16>(time)?
            .checked_mul(60)
            .context("Invalid sleep time")?;
    }
    if target == Target::Mouse {
        if let Some(sensor) = data["calibration"].get("smartTracking") {
            p.tracking_standard = sensor["trackingDistance"]
                .as_u64()
                .filter(|d| (1..=3).contains(d))
                .map(|d| (d as u8 - 1) * 50);
            p.tracking_asym = match (
                sensor["liftOffDistance"].as_u64(),
                sensor["landingDistance"].as_u64(),
            ) {
                (Some(lift @ 2..=26), Some(land @ 1..=25)) if land < lift => Some([
                    (((lift - 2) * 100 + 12) / 24) as u8,
                    (((land - 1) * 100 + 12) / 24) as u8,
                ]),
                _ => None,
            };
            match (
                sensor["isAsymmetric"].as_bool(),
                p.tracking_asym,
                sensor["trackingDistance"].as_u64(),
            ) {
                (Some(true), Some([lift, land]), _) => {
                    p.tracking = Tracking {
                        asymmetric: true,
                        lift,
                        land,
                    };
                    p.has_tracking = true;
                }
                (Some(false), _, Some(distance @ 1..=3)) => {
                    p.tracking.lift = (distance as u8 - 1) * 50;
                    p.has_tracking = true;
                }
                _ => notes.push("Skipped invalid tracking distances".into()),
            }
        }
        let w = &data["scrollWheel"];
        let mode = |v: &Value| match v.as_str() {
            Some("Tactile") => Ok(0),
            Some("FreeSpin") => Ok(1),
            Some("MicroTactile" | "PrecisionTactile") => Ok(2),
            _ => bail!("Unknown scroll wheel mode"),
        };
        p.mode = mode(&w["scrollMode"])?;
        for m in w["disabledModes"]
            .as_array()
            .context("Missing wheel settings")?
        {
            p.enabled &= !(1 << mode(m)?);
        }
        p.reel = w["smartReelEnabled"] == true;
        p.sensitivity = num(&w["smartReelLevel"])?;
        p.accel = w["accelerationEnabled"] == true;
        p.speed = num(&w["accelerationLevel"])?;
    }
    if let Some(rows) = data.get("mappings").filter(|v| !v.is_null()) {
        actions::map_rows(&mut p, None, rows, notes, switches)?;
    }
    if let Some(groups) = data.get("sidePanelMappings").filter(|v| !v.is_null()) {
        for (panel, rows) in groups.as_object().context("Invalid plates")? {
            actions::map_rows(&mut p, Some(panel), rows, notes, switches)?;
        }
    }
    // A profile specifies overrides only. Include standard keys explicitly so
    // switching away from a macro restores the number row on this plate.
    for (i, (_, code, _)) in NUMBERS.into_iter().enumerate() {
        p.maps.entry(64 + i as u16).or_insert(Binding {
            value: code.into(),
            ..Default::default()
        });
    }
    Ok(p)
}

fn depth_action(
    p: &Product,
    id: &str,
    row: &serde_json::Value,
    prev: &crate::game_keys::depth::Mappings,
) -> Option<crate::game_keys::depth::Action> {
    use crate::game_keys::{depth::Action, pad::Mapping};
    if row["outputType"] == "dynamicKeyStrokeGroup" {
        return settings::dynamic(p, id, &row["dynamicKeyStrokeGroup"])
            .ok()
            .map(Action::Keys);
    }
    let action = Action::Pad(Mapping::import(p.model, row).ok()?);
    let mut check = prev.clone();
    check.0.insert(id.to_owned(), action.clone());
    check.validate(p).ok()?;
    Some(action)
}

#[cfg(any(test, feature = "test-support"))]
pub mod fixtures;
#[cfg(test)]
mod turbo;
#[cfg(test)]
mod tests {
    pub(super) use super::fixtures::example;
    use super::fixtures::{convert, doc, envelope, mouse_records};
    use super::*;
    use serde_json::json;
    #[test]
    fn controller_modes_do_not_offer_the_pc_profile_editor() {
        for p in crate::catalog::PRODUCTS
            .values()
            .filter(|p| p.controller_mode_only())
        {
            assert!(!can_import(p));
        }
        for pid in [0xa4c, 0xa78, 0x1025, 0x1032] {
            assert!(can_import(&crate::catalog::PRODUCTS[&pid]));
        }
    }

    #[test]
    fn legacy_mouse_pad_ids_are_scoped_to_their_model_and_usage() {
        for (id, prefix, n) in [(0x50, "HPAD", 7), (0x53, "SPAD", 12)] {
            let p = &crate::catalog::PRODUCTS[&id];
            let other = &crate::catalog::PRODUCTS[&if id == 0x50 { 0x53 } else { 0x50 }];
            let plate = format!("{n}ButtonSide");
            for (i, &(key, usage, _)) in crate::catalog::onboard::keypad::switches(id)
                .iter()
                .enumerate()
            {
                let mut row = json!({"inputID":format!("{prefix}_NUM_{}",i+1),"keyInput":{"pageID":"7","HID":usage.to_string()}});
                assert_eq!(input_for(p, &row, Some(&plate)), Some((0, key)));
                assert_eq!(input_for(p, &row, None), Some((0, key)));
                assert!(input_for(other, &row, None).is_none());
                assert!(input_for(p, &row, Some("2ButtonSide")).is_none());
                row["keyInput"]["HID"] = json!(usage + 1);
                assert!(input_for(p, &row, None).is_none());
            }
            for index in [0, n + 1] {
                assert!(
                    input_for(p, &json!({"inputID":format!("{prefix}_NUM_{index}")}), None)
                        .is_none()
                );
            }
        }
    }

    #[test]
    fn middleware_pad_names_match_the_right_panel_and_hid_usage() {
        for (model, small) in [
            (0x67, 7),
            (0x8d, 0),
            (0x8f, 6),
            (0x93, 7),
            (0x96, 0),
            (0xa7, 6),
            (0xb4, 0),
            (WIRED, 6),
        ] {
            let p = &crate::catalog::PRODUCTS[&model];
            for (prefix, count) in [("HPAD", small), ("SPAD", 12)] {
                for (i, &(key, usage, _)) in NUMBERS.iter().enumerate() {
                    let mut row = json!({
                        "inputID":format!("{prefix}_NUM_{}",i+1),
                        "inputType":"KeyInput",
                        "keyInput":{"pageID":"7","HID":usage.to_string()}
                    });
                    if i >= count {
                        assert!(input_for(p, &row, None).is_none());
                        continue;
                    }
                    let plate = format!("{count}ButtonSide");
                    let (_, mapped) = input_for(p, &row, None).unwrap();
                    let b = p.layout().buttons.iter().find(|b| b.id == mapped).unwrap();
                    assert_eq!(b.input, key);
                    assert_eq!(
                        p.layout()
                            .buttons
                            .iter()
                            .filter(|k| k.view == b.view)
                            .count(),
                        count
                    );
                    assert_eq!(input_for(p, &row, Some(&plate)), Some((0, mapped)));
                    let wrong = if count == 12 {
                        "6ButtonSide"
                    } else {
                        "12ButtonSide"
                    };
                    assert!(input_for(p, &row, Some(wrong)).is_none());
                    row["keyInput"]["HID"] = json!(usage + 1);
                    assert!(input_for(p, &row, None).is_none());
                }
            }
        }
    }

    #[test]
    fn tilt_switch_aliases_are_scoped_to_editable_mouse_inputs() {
        let mut checked = 0;
        for p in crate::catalog::PRODUCTS.values() {
            for b in &p.layout().buttons {
                let id = b.input.trim_start_matches("Repeat");
                if !matches!(id, "ScrollLeft" | "ScrollRight") {
                    continue;
                }
                for shift in [false, true] {
                    let row = json!({"inputID":format!("Repeat{id}"),"isHyperShift":shift});
                    if p.family != "Mouse" {
                        if b.input == id {
                            assert_eq!(input_for(p, &row, None), None);
                        }
                        continue;
                    }
                    let plain = json!({"inputID":id,"isHyperShift":shift});
                    let expected = b
                        .layer_editable(p, shift)
                        .then_some((shift as usize, b.id.as_str()));
                    assert_eq!(input_for(p, &row, None), expected, "{:04X}", p.pid);
                    assert_eq!(input_for(p, &plain, None), expected, "{:04X}", p.pid);
                    assert!(input_for(p, &plain, Some("12ButtonSide")).is_none());
                    checked += 1;
                }
            }
        }
        assert!(checked > 0);
    }

    #[test]
    fn horizontal_scroll_import_preserves_direction_and_repeat() -> Result<()> {
        let mut data = example();
        data["sidePanelMappings"] = json!({});
        data["mappings"] = json!([
            {"inputID":"ScrollLeft","outputType":"mouseGroup","mouseGroup":{"mouseAssignment":"ScrollLeft"}},
            {"inputID":"RepeatScrollRight","outputType":"mouseGroup","mouseGroup":{"mouseAssignment":"ScrollRight"}},
            {"inputID":"ScrollLeft","isHyperShift":true,"outputType":"mouseGroup","mouseGroup":{"mouseAssignment":"RepeatScrollRight"}},
            {"inputID":"ScrollButton","outputType":"mouseGroup","mouseGroup":{"mouseAssignment":"RepeatScrollLeft"}}
        ]);
        let docs = [
            json!({"path":"/account/devices/143/profiles/","common":{"itemsMap":{"id":true}}}),
            doc("/account/devices/143/profiles/id", data.clone()),
        ];
        let p = &crate::catalog::PRODUCTS[&0x8f];
        let (library, _) = convert_buttons(p, &Library::default(), &docs, &[])?;
        let layers = &library.products[&p.model].entries["First"];
        let dedicated = parse(&data, Target::Mouse)?;
        for (layer, switch, expected) in [
            (0, 52, [1, 1, 104, 0, 0, 0, 0]),
            (0, 53, [1, 1, 105, 0, 0, 0, 0]),
            (1, 52, [14, 3, 105, 0, 142, 0, 0]),
            (0, 3, [14, 3, 104, 0, 142, 0, 0]),
        ] {
            let b = p
                .layout()
                .buttons
                .iter()
                .find(|b| crate::catalog::buttons::physical(p, &b.input, &b.view) == Some(switch))
                .unwrap();
            assert_eq!(layers[layer][&b.id].binding.encode()?, expected);
            assert_eq!(
                dedicated.maps[&(u16::from(switch) + 256 * layer as u16)].encode()?,
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn flat_and_grouped_pad_assignments_survive_both_importers() -> Result<()> {
        let mut data = example();
        data["mappings"] = json!([
            {"inputID":"HPAD_NUM_2","inputType":"KeyInput","keyInput":{"pageID":"7","HID":"31"},
             "outputType":"keyboardGroup","keyboardGroup":{"key":{"pageID":"7","HID":"33","flag":0},"modifiers":[]}},
            {"inputID":"HPAD_NUM_3","inputType":"KeyInput","keyInput":{"pageID":7,"HID":32},
             "outputType":"disableGroup"}
        ]);
        data["sidePanelMappings"] = json!({"12ButtonSide":[
            {"inputID":"SPAD_NUM_2","inputType":"KeyInput","isHyperShift":true,
             "keyInput":{"pageID":"7","HID":"31"},"outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_5"}}
        ]});
        let docs = [
            json!({"path":"/account/devices/167/profiles/","common":{"itemsMap":{"id":true}}}),
            doc("/account/devices/167/profiles/id", data.clone()),
        ];
        let (library, _) = convert_buttons(
            &crate::catalog::PRODUCTS[&0xa8],
            &Library::default(),
            &docs,
            &[],
        )?;
        let layers = &library.products[&0xa7].entries["First"];
        assert_eq!(layers[0]["side-2-KEY_2"].binding.value, 33);
        assert_eq!(layers[0]["side-2-KEY_3"].binding.kind, ActionKind::Disabled);
        assert_eq!(layers[1]["side-3-KEY_2"].binding.value, 34);
        // The unedited import is enough for a single, explicit local
        // activation. Neither transport may borrow the other plate's keys.
        let set = &library.products[&0xa7];
        assert!(set.onboard.is_empty());
        for pid in [0xa7, 0xa8] {
            let p = &crate::catalog::PRODUCTS[&pid];
            let activate = |plate| {
                crate::catalog::buttons::live::Plan::manual(
                    p,
                    set,
                    "First",
                    Some(plate),
                    Some(1),
                    &library.macros,
                    false,
                )
            };
            let six = activate(6)?.unwrap();
            assert_eq!(six.key_count(), 2);
            assert_eq!(six.selection(), Some("First"));
            let twelve = activate(12)?.unwrap();
            assert_eq!(twelve.key_count(), 1);
            assert!(twelve.labels()[0].starts_with("Hypershift + "));
        }
        let profile = parse(&data, Target::Mouse)?;
        assert_eq!(profile.maps[&81].value, 33);
        assert_eq!(profile.maps[&82].kind, ActionKind::Disabled);
        assert_eq!(profile.maps[&(65 + 256)].value, 34);
        data["sidePanelMappings"]["12ButtonSide"][0]["inputID"] = json!("HPAD_NUM_2");
        assert!(parse(&data, Target::Mouse).is_err());
        Ok(())
    }

    #[test]
    fn package_review_reports_only_selected_fields_without_rereading_or_changing_the_file()
    -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("mouse.synapse4");
        let package = json!({"productId":0xcc,"profiles":[
            envelope("Review",json!({"guid":"one","pollingRate":500,
                "pollingRateWireless":125,"ledPowerSettings":{"idleValue":3}}))?,
            envelope("Omit",json!({"guid":"two","pollingRate":1000}))?
        ]});
        let bytes = serde_json::to_vec(&package)?;
        std::fs::write(&path, &bytes)?;
        let mut file = crate::profile_file::File::open(&path, None)?;
        let mut fields = FieldReview::default();
        let lib = Library::default();
        let model = route(DOCK).model;
        let choices = reuse::Choices::default();
        let (reviewed, _) = file.merge_reviewed(&lib, model, &choices, Some(&mut fields))?;
        let (plain, _) = file.merge_selected(&lib, model, &choices)?;
        assert_eq!(plain.products, reviewed.products);
        assert_eq!(std::fs::read(&path)?, bytes);
        assert_eq!(fields.profiles.len(), 2);
        std::fs::write(&path, b"changed after opening")?;
        file.options.rows[1].enabled = false;
        file.merge_reviewed(&lib, model, &choices, Some(&mut fields))?;
        assert_eq!(fields.profiles.len(), 1);
        assert_eq!(
            fields.profiles[0].converted,
            ["pollingRate", "pollingRateWireless"]
        );
        assert_eq!(fields.profiles[0].unsupported, ["ledPowerSettings"]);
        Ok(())
    }

    #[test]
    fn share_files_keep_independent_editor_choices_and_review_the_exact_bytes() -> Result<()> {
        use crate::bindings::Step::*;
        let dir = tempfile::tempdir()?;
        let first = dir.path().join("one.synapse4");
        let second = dir.path().join("two.SYNAPSE4");
        for (path, name) in [(&first, "One"), (&second, "Two")] {
            let record = envelope(
                name,
                json!({
                    "guid":"m", "playbackTiming":true, "legacyWheel":true,
                    "macroEvents":[
                        {"Type":4,"Text":"Hello"},
                        {"Type":1,"KeyEvent":{"Makecode":13}},
                        {"Type":"2","MouseEvent":{"MouseButton":"7"}},
                        {"Type":2,"MouseEvent":{"MouseButton":6,"State":0}}
                    ]
                }),
            )?;
            std::fs::write(path, serde_json::to_vec(&json!({"macros":[record]}))?)?;
        }
        let mut staged = crate::synapse::Prepared::open(&[first.clone(), second], || false)?;
        assert_eq!(staged.shares().len(), 2);
        for (path, options) in staged.shares() {
            assert!(!options.timing && !options.legacy && options.wheel);
            if path == first {
                options.timing = true;
                options.legacy = true;
            }
        }
        std::fs::write(first, "changed after review")?;
        let group = staged.read(|| false)?;
        assert_eq!(
            group.drafts[0].steps,
            [
                Text("Hello".into()),
                Delay(500),
                Down(40),
                Up(40),
                Wheel(false),
                HorizontalWheel(false),
                Delay(20),
            ]
        );
        assert_eq!(
            group.drafts[1].steps,
            [
                Text("Hello".into()),
                Down(40),
                Up(40),
                HorizontalWheel(true),
                HorizontalWheel(false),
            ]
        );
        Ok(())
    }

    #[test]
    fn source_monitor_origin_and_scale_affect_only_their_own_spaces() -> Result<()> {
        use crate::bindings::{Step::*, motion::Space};
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("gesture.synapse4");
        let mut gestures = Vec::new();
        for (n, (name, x, y)) in [
            ("Screen", -1920, -1080),
            ("Window", 0, 0),
            ("Start", -24, 12),
        ]
        .into_iter()
        .enumerate()
        {
            gestures.push(envelope(
                name,
                json!({
                    "guid":name, "sourceOrigin":[500,500], "sourceScale":4.0,
                    "macroEvents":[
                        {"Type":"actionBar","recordProfile":{"mmtSetting":n+1}},
                        {"Type":3,"MouseEvent":{"Buffer":[
                            {"x":x,"y":y,"time":12},{"x":x+960,"y":y+540,"time":9}
                        ]}}
                    ]
                }),
            )?);
        }
        std::fs::write(&path, serde_json::to_vec(&json!({"macros":gestures}))?)?;
        let read = |origin, scale| -> Result<Vec<crate::bindings::Sequence>> {
            let mut prepared =
                crate::synapse::Prepared::open(std::slice::from_ref(&path), || false)?;
            let (_, options) = prepared.shares().next().unwrap();
            assert_eq!(options.spaces, [Space::Screen, Space::Window, Space::Start]);
            assert_eq!(options.source_origin, [0, 0]);
            options.source_origin = origin;
            options.screen = [1920, 1080];
            options.scale = scale;
            Ok(prepared.read(|| false)?.drafts)
        };
        let normal = read([-1920, -1080], 1.0)?;
        let zoomed = read([-1920, -1080], 1.5)?;
        assert_eq!(normal[..2], zoomed[..2]);
        let events = |i: usize, group: &[crate::bindings::Sequence]| {
            let [Path(stroke)] = group[i].steps.as_slice() else {
                panic!()
            };
            stroke.events().collect::<Vec<_>>()
        };
        assert_eq!(
            events(0, &normal),
            [Cursor(0, 0), Delay(12), Cursor(32768, 32768), Delay(9)]
        );
        assert_eq!(
            events(1, &normal),
            [
                Foreground(0, 0),
                Delay(12),
                Foreground(32768, 32768),
                Delay(9)
            ]
        );
        assert_eq!(
            events(2, &normal),
            [Offset(-24, 12), Delay(12), Offset(936, 552), Delay(9)]
        );
        assert_eq!(
            events(2, &zoomed),
            [Offset(-16, 8), Delay(12), Offset(624, 368), Delay(9)]
        );
        assert!(read([0, 0], 1.0)?.iter().all(|seq| seq.name != "Screen"));
        assert!(read([i32::MIN, 0], 1.0).is_err());
        assert!(read([0, 0], f64::NAN).is_err());
        Ok(())
    }

    #[test]
    fn share_macro_review_counts_broken_envelopes_missing_rows_and_failed_callers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("selection.synapse4");
        let mut broken = envelope("Broken", json!({"guid":"other","macroEvents":[]}))?;
        broken["hash"] = json!("invalid");
        let doc = json!({"macros":[
            broken,
            envelope("Missing", json!({"guid":"bad"}))?,
            envelope("Caller", json!({"guid":"parent","macroEvents":[{"Type":7,"guid":"bad"}]}))?,
            envelope("Independent", json!({"guid":"good","macroEvents":[{"Type":0,"Number":0.1}]}))?,
            envelope("Duplicate", json!({"guid":"good","macroEvents":[{"Type":999}]}))?,
            envelope("Ambiguous", json!({"guid":"a","macroEvents":[{"Type":7,"guid":"good"}]}))?
        ]});
        std::fs::write(&path, serde_json::to_vec(&doc)?)?;
        let group = crate::synapse::read_group(&[path])?;
        assert_eq!(group.skipped, 5);
        assert_eq!(group.drafts.len(), 1);
        assert_eq!(group.drafts[0].name, "Independent");
        for name in ["Broken", "Missing", "Caller", "Duplicate", "Ambiguous"] {
            assert!(group.warnings.iter().any(|s| s.contains(name)));
        }
        Ok(())
    }

    #[test]
    fn package_omissions_cover_nested_and_flat_actions_without_losing_key_tuning() -> Result<()> {
        use crate::{catalog::onboard::actuation::Tuning, profile_file::Options};
        let action = |id| json!({"outputType":"macroGroup","macroGroup":{"guid":id,"macroPlaybackOption":"Once"}});
        let mut tuned = action("a");
        tuned["actuationPoint"] = json!({"0":19656,"1":256});
        tuned["rapidTrigger"] = json!({"continuous":true,"makeSensitivity":2,"breakSensitivity":4});
        let mut flat = action("a");
        flat["inputID"] = json!("KEY_D");
        let data = json!({"guid":"test","mappings":[
            {"inputID":"KEY_A","inputType":"AnalogInput","mapping":[tuned,{"outputType":"defaultGroup"}]},
            {"inputID":"KEY_C","inputType":"AnalogInput","mapping":[action("b")]},
            {"inputID":"KEY_S","inputType":"AnalogInput","mapping":[action("x"),action("y")]},
            flat
        ]});
        let doc = json!({"productId":719,"profiles":[envelope("Keys", data)?],"macros":[
            envelope("Call", json!({"guid":"a","macroEvents":[{"Type":7,"guid":"child"}]}))?,
            envelope("Nested", json!({"guid":"child","macroEvents":[{"Type":0,"Number":12}]}))?,
            envelope("Other", json!({"guid":"b","macroEvents":[{"Type":0,"Number":37}]}))?
        ]});
        let mut options = Options::default();
        let package = package::Package::open(&serde_json::to_vec(&doc)?, &mut options)?;
        let choice = &options.rows[0];
        assert!(choice.missing.is_empty());
        assert_eq!(choice.assignments.len(), 2);
        assert_eq!(choice.assignments[0].name, "Call");
        assert_eq!(choice.assignments[1].name, "Other");
        let load = |options: &Options| {
            package
                .clone()
                .merge(options, &Library::default(), &Default::default())
        };
        let (all, _) = load(&options)?;
        assert_eq!(all.macros.len(), 3);
        let keys = &all.products[&719].entries["Keys"][0];
        assert_eq!(keys["KEY_A"].name.as_deref(), Some("Call"));
        assert_eq!(keys["KEY_D"].name.as_deref(), Some("Call"));
        assert!(!keys.contains_key("KEY_S"));
        options.rows[0].assignments[0].enabled = false;
        let (some, _) = load(&options)?;
        assert_eq!(some.macros.len(), 1);
        assert_eq!(some.macros[0].name, "Other");
        let profile = &some.products[&719];
        let keys = &profile.entries["Keys"][0];
        assert_eq!(keys.len(), 1);
        assert_eq!(keys["KEY_C"].name.as_deref(), Some("Other"));
        let tuning = Tuning::get(&profile.preferences["Keys"]).unwrap();
        assert_eq!(tuning.keys["KEY_A"].point, Some(12));
        assert_eq!(tuning.keys["KEY_A"].rapid.unwrap().down, 2);
        Ok(())
    }

    #[test]
    fn profile_display_requirements_follow_only_selected_macros_and_nested_calls() -> Result<()> {
        use crate::{bindings::motion::Space, profile_file::Options};
        let plain = envelope("Settings", json!({"guid":"a","pollingRate":500}))?;
        let screen = envelope(
            "Screen",
            json!({"guid":"s","macroEvents":[
                {"Type":3,"MouseEvent":{"Buffer":[{"x":40,"y":40,"time":5}]}},
                {"Type":2,"MouseEvent":{"MouseButton":6}}
            ]}),
        )?;
        let open = |doc: Value| -> Result<_> {
            let mut options = Options::default();
            let package = package::Package::open(&serde_json::to_vec(&doc)?, &mut options)?;
            // Simulate a platform where no display size was available at review.
            options.target_screen = None;
            options.screen = [0, 0];
            options.scale = 1.;
            Ok((package, options))
        };
        let load = |package: &package::Package, options: &Options| {
            package
                .clone()
                .merge(options, &Library::default(), &Default::default())
        };
        let (plain_package, plain_options) = open(json!({
            "productId":0xcc,"profiles":[plain],"macros":[screen]
        }))?;
        assert!(plain_options.valid_geometry());
        assert!(!plain_options.movement && !plain_options.wheel);
        assert!(load(&plain_package, &plain_options)?.0.macros.is_empty());

        let action = |id: &str| {
            json!({"inputID":"KEY_A","outputType":"macroGroup",
            "macroGroup":{"guid":id,"macroPlaybackOption":"Once"}})
        };
        let (package, mut options) = open(json!({"productId":719,
            "profiles":[
                envelope("Pointer",json!({"guid":"p","mappings":[action("call")]}))?,
                envelope("Cursor",json!({"guid":"q","mappings":[action("offset")]}))?
            ],
            "macros":[
                envelope("Call",json!({"guid":"call","macroEvents":[{"Type":"7","guid":"s"}]}))?,
                screen,
                envelope("Offset",json!({"guid":"offset","macroEvents":[
                    {"Type":"actionBar","recordProfile":{"mmtSetting":3}},
                    {"Type":3,"MouseEvent":{"Buffer":[{"x":-20,"y":30,"time":5}]}}
                ]}))?
            ]
        }))?;
        assert!(!options.valid_geometry());
        assert!(options.selected_macro_hints().wheel);
        assert!(options.selected_macro_hints().assume_screen);
        assert!(load(&package, &options).is_err());
        options.rows[0].assignments[0].enabled = false;
        assert!(options.valid_geometry());
        let hints = options.selected_macro_hints();
        assert_eq!(hints.spaces, [Space::Start]);
        assert!(!hints.assume_screen && !hints.wheel);
        let (subset, _) = load(&package, &options)?;
        assert_eq!(subset.macros.len(), 1);
        assert_eq!(subset.macros[0].name, "Offset");
        options.rows[0].select(true);
        assert!(!options.valid_geometry());
        options.rows[0].select(false);
        assert!(options.valid_geometry());
        options.rows[0].select(true);
        options.screen = [1920, 1080];
        assert!(options.valid_geometry());
        assert_eq!(
            options.selected_macro_hints().spaces,
            [Space::Screen, Space::Start]
        );
        assert_eq!(load(&package, &options)?.0.macros.len(), 3);
        Ok(())
    }

    #[test]
    fn profile_calls_follow_editor_row_numbers_and_keep_an_unrelated_local_macro() -> Result<()> {
        use crate::{
            bindings::{Sequence, Step},
            profile_file::Options,
        };
        let mut before = Library::default();
        before.macros.push(Sequence {
            name: "Child".into(),
            steps: vec![Step::Delay(77)],
        });
        for kind in [json!(7), json!("7"), json!(7.0)] {
            let doc = json!({"productId": WIRED, "profiles": [envelope("First", example())?],
                "macros": [
                    envelope("Parent", json!({"guid":"g", "macroEvents":[{"Type":kind,"guid":"child"}]}))?,
                    envelope("Child", json!({"guid":"child", "macroEvents":[{"Type":0,"Number":0.125}]}))?
                ]
            });
            let mut options = Options::default();
            let package = package::Package::open(&serde_json::to_vec(&doc)?, &mut options)?;
            let (saved, _) = package
                .clone()
                .merge(&options, &before, &Default::default())?;
            assert_eq!(saved.macros.len(), 3, "Type {kind}");
            assert_eq!(saved.macros[0], before.macros[0]);
            let parent = &saved.profiles[0].macro_names[&65];
            let parent = saved.macros.iter().find(|m| m.name == *parent).unwrap();
            let [Step::Macro(child)] = parent.steps.as_slice() else {
                panic!()
            };
            assert_ne!(child, "Child");
            let child = saved.macros.iter().find(|m| m.name == *child).unwrap();
            assert_eq!(child.steps, [Step::Delay(125)]);
            assert_eq!(
                package.merge(&options, &saved, &Default::default())?.0,
                saved
            );
        }
        Ok(())
    }

    #[test]
    fn dense_share_records_agree_in_both_pickers_and_allow_the_receiver_alias() -> Result<()> {
        use crate::{bindings::Step, model::DONGLE, profile_file::File};
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("selection.synapse4");
        let mut doc = json!({
            "productId": DONGLE,
            "profiles": [envelope("First", example())?],
            "macros": [envelope("Jump", json!({
                "guid":"g", "macroEvents":vec![json!({"Type":1,"KeyEvent":{"Makecode":65}});2048]
            }))?]
        });
        std::fs::write(&path, serde_json::to_vec(&doc)?)?;
        let profile = File::open(&path, Some(WIRED))?;
        let (lib, _) = profile.merge(&Library::default(), route(WIRED).model)?;
        let macros = crate::synapse::read_group(std::slice::from_ref(&path))?;
        assert_eq!(lib.macros, macros.drafts);
        assert_eq!(lib.macros[0].steps.len(), 4096);
        assert!(
            lib.macros[0]
                .steps
                .chunks_exact(2)
                .all(|pair| pair == [Step::Down(4), Step::Up(4)])
        );
        doc.as_object_mut().unwrap().remove("macros");
        std::fs::write(&path, serde_json::to_vec(&doc)?)?;
        let profile = File::open(&path, Some(WIRED))?;
        assert_eq!(profile.options.rows.len(), 1);
        assert!(!profile.options.warnings.is_empty());
        Ok(())
    }

    #[test]
    fn profile_file_preserves_shared_calibration_and_checks_each_envelope() -> Result<()> {
        use crate::profile_file::File;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("selection.synapse4");
        let mut doc = json!({"productId":WIRED,"profiles":[envelope("First",example())?],"macros":[
            envelope("Jump",json!({"guid":"g","macroEvents":[
                {"Type":1,"KeyEvent":{"Makecode":65}},{"Type":2,"MouseEvent":{"MouseButton":6}}
            ]}))?
        ]});
        let load = |d: &Value| -> Result<File> {
            std::fs::write(&path, serde_json::to_vec(d)?)?;
            File::open(&path, None)
        };
        let mut file = load(&doc)?;
        assert!(file.options.wheel);
        assert!(!file.options.timing);
        // Opening the same share file in Macro is independent of the device
        // catalog and never requires importing its profiles.
        let mut macro_doc = doc.clone();
        macro_doc["productId"] = json!(65535);
        macro_doc["profiles"] = json!([]);
        std::fs::write(&path, serde_json::to_vec(&macro_doc)?)?;
        let just_macros = crate::synapse::read_group(std::slice::from_ref(&path))?;
        assert_eq!(just_macros.drafts.len(), 1);
        assert_eq!(just_macros.drafts[0].name, "Jump");
        assert_eq!(
            just_macros.drafts[0].steps,
            [Down(4), Up(4), HorizontalWheel(false)]
        );
        assert!(just_macros.warnings.iter().any(|s| s.contains("wheel")));
        macro_doc["macros"][0]["hash"] = json!("invalid");
        std::fs::write(&path, serde_json::to_vec(&macro_doc)?)?;
        assert!(crate::synapse::read_group(std::slice::from_ref(&path)).is_err());
        file.options.legacy = true;
        file.options.timing = true;
        let model = route(DOCK).model;
        let (mut lib, _) = file.merge(&Library::default(), model)?;
        use crate::bindings::Step::*;
        assert_eq!(
            lib.macros[0].steps,
            vec![Down(4), Up(4), Wheel(true), Delay(20)]
        );
        assert_eq!(lib.macros[0].name, "Jump");
        let mut alias = lib.clone();
        alias.macros[0].name = "Saved".into();
        alias.profiles.clear();
        let choices = reuse::Choices::reusing([("Jump".into(), "Saved".into())].into());
        let mut package = load(&doc)?;
        package.options.legacy = true;
        package.options.timing = true;
        let (reused, _) = package.merge_selected(&alias, model, &choices)?;
        assert_eq!(reused.macros, alias.macros);
        assert_eq!(reused.profiles[0].macro_names[&65], "Saved");
        assert_eq!(package.merge_selected(&reused, model, &choices)?.0, reused);
        lib.profiles[0].has_tracking = true;
        lib.profiles[0].tracking.lift = 100;
        lib.profiles[0].tracking_standard = Some(100);
        let mut again = load(&doc)?;
        again.options.legacy = true;
        again.options.timing = true;
        assert_eq!(again.merge(&lib, model)?.0, lib);
        doc["macros"][0]["hash"] = json!("invalid");
        let missing = load(&doc)?;
        assert_eq!(missing.options.rows[0].missing.len(), 1);
        assert!(!missing.options.warnings.is_empty());
        let (without, _) = missing.merge(&Library::default(), model)?;
        assert!(without.macros.is_empty());
        assert!(without.profiles[0].macro_names.is_empty());
        doc["profiles"][0]["hash"] = json!("invalid");
        assert!(load(&doc).is_err());
        Ok(())
    }

    #[test]
    fn dynamic_actions_import_into_the_local_layer_only() -> Result<()> {
        use crate::game_keys::depth::{Mappings, Trigger};
        let p = &crate::catalog::PRODUCTS[&719];
        let document = json!({"name":"Jump","guid":"id","mappings":[
          {"inputID":"KEY_A","inputType":"AnalogInput","mapping":[
            {"outputType":"dynamicKeyStrokeGroup","dynamicKeyStrokeGroup":{
             "actuationDownPressTopValue":19656,"actuationDownPressBottomValue":57330,
             "actuationUpPressTopValue":19656,"actuationUpPressBottomValue":57330,
             "key1":{"keyboardGroup":{"key":"KEY_F","modifiers":["KEY_LEFT_CTRL"]},
                "triggers":{"actuationDownTopState":"CONTINUOUS","actuationDownBottomState":"CONTINUOUS","actuationUpBottomState":"NONE","actuationUpTopState":"ONCE"}},
             "key2":{"keyboardGroup":{"key":""},"triggers":{"actuationDownTopState":"NONE"}}}},
            {"outputType":"defaultGroup"}]},
          {"inputID":"KEY_B","outputType":"dynamicKeyStrokeGroup","dynamicKeyStrokeGroup":{}}
        ]});
        let docs = vec![
            json!({"path":"/account/devices/719/profiles/","common":{"itemsMap":{"id":true}}}),
            doc("/account/devices/719/profiles/id", document),
        ];
        let (out, summary) = convert_buttons(p, &Library::default(), &docs, &[])?;
        assert!(
            summary.contains("1 button assignments · 1 unsupported"),
            "{summary}"
        );
        let set = &out.products[&719];
        assert!(set.entries["Jump"][0].is_empty());
        let d = Mappings::get(&set.preferences["Jump"]).unwrap().0["KEY_A"]
            .keys()
            .unwrap();
        assert_eq!(d.levels, [12, 35, 35, 12]);
        assert_eq!(
            d.rows[0].points,
            [Trigger::Hold, Trigger::Hold, Trigger::None, Trigger::Tap]
        );
        assert_eq!(d.rows[0].label(), "Ctrl + F");
        assert_eq!(convert_buttons(p, &out, &docs, &[])?.0, out);
        Ok(())
    }

    #[test]
    fn boss_import_links_only_the_shifted_buttons_and_never_enables_links() -> Result<()> {
        use crate::product::boss::{self, Action};
        let p = &crate::catalog::PRODUCTS[&boss::MODEL];
        for (selector, expected) in [
            (0, Action::Minimize),
            (1, Action::Switch),
            (2, Action::View),
            (3, Action::Lock),
            (4, Action::Website),
        ] {
            let document = json!({"name":"Office","guid":"id","bossKey":selector,"mappings":[
                {"inputID":"Button4","isHyperShift":true,"outputType":"mouseGroup","mouseGroup":{"mouseAssignment":"BossKey"},"launchGroup":{"url":"https://example.invalid"}},
                {"inputID":"Button5","isHyperShift":true,"outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_G"}}
            ]});
            let docs = vec![
                json!({"path":"/account/devices/185/profiles/","common":{"itemsMap":{"id":true}}}),
                doc("/account/devices/185/profiles/id", document),
            ];
            let (out, _) = convert_buttons(p, &Library::default(), &docs, &[])?;
            let set = &out.products[&boss::MODEL];
            let layers = &set.entries["Office"];
            let local = &set.preferences["Office"];
            assert!(layers[0].is_empty());
            assert_eq!(Action::selected(local), Some(expected));
            assert_eq!(
                layers[1].get("Button4").map(|a| a.binding.clone()),
                expected.shortcut()
            );
            assert_eq!(layers[1]["Button5"].binding.value, 10);
            assert!(!local.contains_key(&boss::marker("Button5")));
            assert!(!serde_json::to_string(set)?.contains("example.invalid"));
            assert_eq!(convert_buttons(p, &out, &docs, &[])?.0, out);
        }
        Ok(())
    }

    #[test]
    fn importing_combined_commands_never_binds_just_the_keyboard_half() -> Result<()> {
        use crate::{bindings::combined::Combined, product::Preference};
        let p = &crate::catalog::PRODUCTS[&708];
        let document = json!({"name":"Combined","guid":"id","mappings":[
          {"inputID":"KEY_A","outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_F","modifiers":["KEY_LEFT_CTRL"],"mouseGroup":{"mouseAssignment":"Click"}}},
          {"inputID":"KEY_B","outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_Q","mouseGroup":{"mouseAssignment":"Unknown"}}}]});
        let docs = vec![
            json!({"path":"/account/devices/708/profiles/","common":{"itemsMap":{"id":true}}}),
            doc("/account/devices/708/profiles/id", document),
        ];
        let (out, summary) = convert_buttons(p, &Library::default(), &docs, &[])?;
        assert!(
            summary.contains("1 button assignments · 1 unsupported"),
            "{summary}"
        );
        let set = &out.products[&708];
        assert!(set.entries["Combined"][0].is_empty());
        let Preference::Combined(c) = &set.preferences["Combined"][&Combined::key("KEY_A", false)]
        else {
            panic!()
        };
        assert_eq!(c.keyboard.mods, 1);
        assert_eq!(c.keyboard.value, 9);
        assert_eq!(c.mouse.value, 1);
        assert_eq!(convert_buttons(p, &out, &docs, &[])?.0, out);
        Ok(())
    }

    #[test]
    fn keyboard_import_keeps_both_press_depth_and_nested_assignment() -> Result<()> {
        use crate::catalog::onboard::actuation::{Tuning, priority::Feature};
        let p = &crate::catalog::PRODUCTS[&719];
        let document = json!({
            "bottomDeadzone":{"value":"stable"},
            "interruptKey":{"isEnabled":true,"interruptionKey":"dedicated","interrupts":["KEY_A","KEY_D"]},
            "name":"Regional","guid":"id","actuationPoint":{"0":2.4,"1":2.4},
            "snapTap":{"isEnabled":true,"keyList":[{"key1":"KEY_A","key2":"KEY_D","mode":"NEUTRAL"}]},
            "singleKeySnapTap":{"isEnabled":true,"keyList":[{"keyMapMake":"KEY_E","keyMapBreak":"KEY_F"}]},
            "continuousRapidTrigger":true,
            "mappings":[
              {"inputID":"KEY_A","inputType":"AnalogInput","mapping":[
                {"outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_B"},"actuationPoint":{"0":19656,"1":256},
                 "rapidTrigger":{"continuous":true,"makeSensitivity":2,"breakSensitivity":4}},
                {"outputType":"defaultGroup"}]},
              {"inputID":"KEY_D","inputType":"AnalogInput","mapping":[
                {"outputType":"keyboardGroup","keyboardGroup":{},"actuationPoint":{"0":3276,"1":1638}}]}
            ]
        });
        let docs = vec![
            json!({"path":"/account/devices/719/profiles/","common":{"itemsMap":{"id":true}}}),
            doc("/account/devices/719/profiles/id", document),
        ];
        let (out, report) = convert_buttons(p, &Library::default(), &docs, &[])?;
        assert!(
            report.contains("1 button assignments · 0 unsupported"),
            "{report}"
        );
        let profile = &out.products[&719];
        assert_eq!(profile.entries["Regional"][0]["KEY_A"].binding.value, 5);
        let settings = Tuning::get(&profile.preferences["Regional"]).unwrap();
        assert_eq!(settings.dead_zone.unwrap().label(), "Stable");
        let interrupt = settings.interruption.as_ref().unwrap();
        assert!(interrupt.enabled && interrupt.dedicated);
        assert_eq!(interrupt.keys, [31, 33]);
        assert_eq!(settings.keys["KEY_A"].point, Some(12));
        assert_eq!(settings.keys["KEY_A"].release, Some(256));
        let rapid = settings.keys["KEY_A"].rapid.unwrap();
        assert_eq!((rapid.enabled, rapid.down, rapid.up), (true, 2, 4));
        assert_eq!(settings.keys["KEY_D"].point, Some(2));
        assert_eq!(settings.keys["KEY_S"].point, Some(24));
        assert_eq!(settings.priority[&Feature::Tap].rows[0].mode, 3);
        assert_eq!(settings.priority[&Feature::Flex].rows[0].second, 9);
        assert_eq!(convert_buttons(p, &out, &docs, &[])?.0, out);
        Ok(())
    }
    #[test]
    fn catalog_primary_macro_stays_unbound_in_a_profiles_only_import() -> Result<()> {
        let receiver = &crate::catalog::PRODUCTS[&0xa8];
        let mut data = example();
        data["mappings"] = json!([{"inputID":"LeftClick","outputType":"macroGroup",
            "macroGroup":{"guid":"g","macroPlaybackOption":"Once"}}]);
        data["sidePanelMappings"] = json!({});
        let docs = [
            json!({"path":"/account/devices/167/profiles/","common":{"itemsMap":{"id":true}}}),
            doc("/account/devices/167/profiles/id", data),
        ];
        let ms = mouse_records().1;
        let (lib, report) = convert_buttons(receiver, &Library::default(), &docs, &ms)?;
        assert!(report.contains("Left click kept"), "{report}");
        assert_eq!(lib.macros.len(), 1);
        let layers = &lib.products[&167].entries["First"];
        assert!(layers.iter().all(BTreeMap::is_empty));
        assert_eq!(lib, convert_buttons(receiver, &lib, &docs, &ms)?.0);
        Ok(())
    }

    #[test]
    fn catalog_profiles_follow_primary_pid_preserve_panels_and_do_not_overwrite() {
        let receiver = &crate::catalog::PRODUCTS[&0xa8];
        let mut profile = example();
        profile["mappings"] = json!([
            {"inputID":"ScrollButton","outputType":"keyboardGroup",
             "keyboardGroup":{"key":"KEY_A","modifiers":["KEY_LEFT_CTRL","KEY_RIGHT_ALT"]}},
            {"inputID":"ScrollButton","outputType":"unsupported"},
            {"inputID":"LeftClick","outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_B","modifiers":[]}},
            {"inputID":"KEY_1","outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_B","modifiers":[]}},
            {"inputID":"RightClick","outputType":"macroGroup","macroGroup":{"guid":"missing","macroPlaybackOption":"Toggle"}},
            {"inputID":"ScrollDown","outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_A","modifiers":["UNKNOWN"]}}
        ]);
        profile["sidePanelMappings"]["6ButtonSide"] = json!([
            {"inputID":"KEY_1","isHyperShift":true,"outputType":"macroGroup",
             "macroGroup":{"guid":"g","macroPlaybackOption":"Repeat","repeatCount":3}}
        ]);
        let docs = vec![
            json!({"path":"/account/devices/167/profiles/","common":{"itemsMap":{"id":true,"removed":false}}}),
            doc("/account/devices/167/profiles/id", profile),
            doc(
                "/account/devices/167/deviceMetadatas/1",
                json!({"activeProfileGuid":"id"}),
            ),
            json!({"path":"/account/devices/168/profiles/","common":{"itemsMap":{"wrong":true}}}),
        ];
        let ms = vec![
            json!({"guid":"g","name":"Named","appEngine":{"events":[{"type":"delay","ms":30}]}}),
        ];
        let mut lib = Library::default();
        lib.merge_one(
            from_engine(
                "Named",
                &json!({"appEngine":{"events":[{"type":"delay","ms":10}]}}),
                &[],
            )
            .unwrap(),
        );
        let (mut next, report) = convert_buttons(receiver, &lib, &docs, &ms).unwrap();
        assert!(report.contains("4 button assignments · 5 unsupported"));
        assert_eq!(next.macros[0], lib.macros[0]);
        assert_eq!(next.macros[1].name, "Named (2)");
        assert_eq!(next.products[&167].selected, "First");
        let layers = &next.products[&167].entries["First"];
        assert_eq!(layers[0]["ScrollButton"].binding.mods, 0x41);
        assert_eq!(layers[1]["side-2-KEY_1"].binding.count, 3);
        assert_eq!(layers[1]["side-2-KEY_1"].name.as_deref(), Some("Named (2)"));
        assert_eq!(layers[1]["side-3-KEY_1"].binding.value, 33);
        assert_eq!(
            next,
            convert_buttons(receiver, &next, &docs, &ms).unwrap().0
        );
        next.products
            .get_mut(&167)
            .unwrap()
            .entries
            .get_mut("First")
            .unwrap()[0]
            .clear();
        let (again, _) = convert_buttons(receiver, &next, &docs, &ms).unwrap();
        assert!(again.products[&167].entries["First"][0].is_empty());
        assert_eq!(again.products[&167].selected, "First");
        assert!(again.products[&167].entries.contains_key("First (2)"));
        assert_eq!(
            again,
            convert_buttons(receiver, &again, &docs, &ms).unwrap().0
        );
        assert!(again.profiles.is_empty());
    }

    #[test]
    fn catalog_rejects_incompatible_playback_before_staging_macros_or_dependencies() -> Result<()> {
        use crate::bindings::{Sequence, Step};
        let mut before = Library::default();
        before.merge_one(Sequence {
            name: "Child".into(),
            steps: vec![Step::Delay(24)],
        });
        before.folders.set_delay_mode("Child", 2);
        let macros = [
            json!({"name":"Shared","guid":"bad","delaySetting":3,"appEngine":{"events":[
                {"type":"macro","flag":0,"guid":"child"}
            ]}}),
            json!({"name":"Child","guid":"child","delaySetting":1,"appEngine":{"events":[{"type":"delay","ms":12}]}}),
            json!({"name":"Shared","guid":"ok","delaySetting":2,"appEngine":{"events":[{"type":"delay","ms":8}]}}),
        ];
        let rows = [records::Record {
            scope: Default::default(),
            active: false,
            data: json!({"guid":"test","name":"Keys","mappings":[
                {"inputID":"KEY_A","outputType":"macroGroup","macroGroup":{"guid":"bad","macroPlaybackOption":"Phased"}},
                {"inputID":"KEY_B","outputType":"macroGroup","macroGroup":{"guid":"ok","macroPlaybackOption":"Once"}},
                {"inputID":"KEY_C","outputType":"macroGroup","macroGroup":{"guid":"ok","macroPlaybackOption":"Sequence"}}
            ]}),
        }];
        let p = &crate::catalog::PRODUCTS[&0x257];
        let mut batch = Batch::new(&before, &Default::default());
        let totals = merge_catalog(p, &rows, &macros, &mut batch)?;
        assert_eq!((totals.imported, totals.skipped), (1, 2));
        assert_eq!(
            batch.names,
            BTreeMap::from([("ok".into(), "Shared".into())])
        );
        let out = batch.out;
        assert_eq!(out.macros.len(), 2);
        assert_eq!(out.macros[0], before.macros[0]);
        assert_eq!(out.macros[1].steps, [Step::Delay(8)]);
        assert_eq!(
            out.products[&p.model].entries["Keys"][0]["KEY_B"]
                .name
                .as_deref(),
            Some("Shared")
        );
        assert_eq!(out.folders.delay_mode("Child"), 2);
        assert_eq!(out.folders.delay_mode("Shared"), 2);
        out.folders.validate(&out.macros)?;

        // Replaying a reuse choice must only touch the accepted assignment.
        before.merge_one(Sequence {
            name: "Saved".into(),
            steps: vec![Step::Delay(8)],
        });
        let choices = reuse::Choices::reusing([("Shared".into(), "Saved".into())].into());
        let mut replay = Batch::new(&before, &choices);
        merge_catalog(p, &rows, &macros, &mut replay)?;
        replay.session.verify()?;
        assert_eq!(replay.out.macros, before.macros);
        assert_eq!(replay.out.folders, before.folders);
        let keys = &replay.out.products[&p.model].entries["Keys"][0];
        assert_eq!(keys.len(), 1);
        assert_eq!(keys["KEY_B"].name.as_deref(), Some("Saved"));
        Ok(())
    }

    #[test]
    fn keyboard_import_can_skip_all_unknown_rows_without_creating_profiles() {
        let keyboard = &crate::catalog::PRODUCTS[&0x257];
        let mut docs = vec![
            json!({"path":"/account/devices/599/profiles/","common":{"itemsMap":{"id":true}}}),
            doc(
                "/account/devices/599/profiles/id",
                json!({
                    "guid":"id","name":"Typing","mappings":[
                        {"inputID":"KEY_A","outputType":"unknown"},
                        {"inputID":"KEY_B","outputType":"macroGroup","macroGroup":{"guid":"x","macroPlaybackOption":"Once"}}
                    ]
                }),
            ),
        ];
        let lib = Library::default();
        let (next, report) = convert_buttons(keyboard, &lib, &docs, &[]).unwrap();
        assert_eq!(next, lib);
        assert!(report.contains("2 unsupported"));
        docs[1] = doc(
            "/account/devices/599/profiles/id",
            json!({
                "guid":"id","name":"Typing","mappings":[
                    {"inputID":"KEY_A","outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_PAGE_UP","modifiers":["SHIFT"]}}
                ]
            }),
        );
        let (next, _) = convert_buttons(keyboard, &lib, &docs, &[]).unwrap();
        let key = &next.products[&599].entries["Typing"][0]["KEY_A"];
        assert_eq!(key.label(), "Shift + Page Up");
        assert!(next.macros.is_empty());
    }

    #[test]
    fn import_keeps_queue_assignment_as_a_local_review_and_never_downgrades_phases() -> Result<()> {
        let ms = [
            json!({"guid":"g","name":"Exact name","appEngine":{"events":[{"type":"delay","ms":20}]}}),
        ];
        let load = |mode: &str| {
            let mut data = example();
            data["sidePanelMappings"]["12ButtonSide"][0]["macroGroup"]["macroPlaybackOption"] =
                json!(mode);
            let docs = [
                json!({"path":"/account/devices/231/profiles/","common":{"itemsMap":{"id":true}}}),
                doc("/account/devices/231/profiles/id", data),
            ];
            convert(&Library::default(), &docs, &ms)
        };
        let (lib, _) = load("Queue")?;
        let p = &lib.profiles[0];
        assert_eq!(p.maps[&65].kind, ActionKind::MacroQueue);
        assert_eq!(p.macro_names[&65], "Exact name");
        assert!(
            p.device_keys_ready()
                .unwrap_err()
                .to_string()
                .contains("Exact name")
        );
        assert!(p.maps[&65].encode().is_err());
        assert!(load("Sequence").is_err());
        assert!(load("Phased").is_err());
        Ok(())
    }
    #[test]
    fn rejected_dedicated_profile_rolls_back_nested_modes_before_names_are_reused() -> Result<()> {
        use crate::bindings::{Sequence, Step};
        let mut before = Library::default();
        before.merge_one(Sequence {
            name: "Child".into(),
            steps: vec![Step::Delay(25)],
        });
        before.folders.set_delay_mode("Child", 2);
        let mut bad = example();
        bad["sidePanelMappings"]["12ButtonSide"][0]["macroGroup"]["macroPlaybackOption"] =
            json!("Phased");
        let mut good = example();
        good["guid"] = json!("second");
        good["name"] = json!("Second");
        good["sidePanelMappings"]["12ButtonSide"][0]["macroGroup"]["guid"] = json!("valid");
        let records = [bad, good].map(|data| records::Record {
            scope: Default::default(),
            data,
            active: false,
        });
        let macros = [
            json!({"name":"Shared","guid":"g","delaySetting":3,"appEngine":{"events":[
                {"type":"macro","flag":0,"guid":"nested"}
            ]}}),
            json!({"name":"Child","guid":"nested","delaySetting":1,"appEngine":{"events":[{"type":"delay","ms":12}]}}),
            json!({"name":"Shared","guid":"valid","delaySetting":2,"appEngine":{"events":[{"type":"delay","ms":8}]}}),
        ];
        let mut batch = Batch::new(&before, &Default::default());
        assert_eq!(
            merge_target(WIRED, Target::Mouse, &records, &macros, &mut batch),
            1
        );
        assert!(
            batch
                .warnings
                .iter()
                .any(|w| w.contains("different playback type"))
        );
        let out = batch.out;
        assert_eq!(out.profiles.len(), 1);
        assert_eq!(out.profiles[0].macro_names[&65], "Shared");
        assert_eq!(out.macros.len(), 2);
        assert_eq!(out.macros[1].steps, [Step::Delay(8)]);
        assert_eq!(out.folders.delay_mode("Child"), 2);
        assert_eq!(out.folders.delay_mode("Child (2)"), 0);
        assert_eq!(out.folders.delay_mode("Shared"), 2);
        out.folders.validate(&out.macros)
    }

    #[test]
    fn phased_profile_follows_nested_references_in_the_correct_section() -> Result<()> {
        use crate::bindings::{MacroPart, Step};
        let mut data = example();
        data["sidePanelMappings"]["12ButtonSide"][0]["macroGroup"]["macroPlaybackOption"] =
            json!("Phased");
        let docs = [
            json!({"path":"/account/devices/231/profiles/","common":{"itemsMap":{"id":true}}}),
            doc("/account/devices/231/profiles/id", data),
        ];
        let mut ms = [
            json!({"name":"Draw","guid":"g","appEngine":{"pressEvents":[],"holdEvents":[],"releaseEvents":[{"type":"macro","flag":0,"guid":"child"}]}}),
            json!({"name":"End","guid":"child","delaySetting":1,"appEngine":{"events":[{"type":"delay","ms":12}]}}),
        ];
        let (lib, _) = convert(&Library::default(), &docs, &ms)?;
        assert_eq!(lib.macros.len(), 2);
        assert_eq!(lib.profiles[0].macro_names[&65], "Draw");
        assert_eq!(lib.folders.delay_mode("End"), 1);
        let draw = lib.macros.iter().find(|m| m.name == "Draw").unwrap();
        assert_eq!(
            draw.steps,
            [
                Step::Part(MacroPart::Press),
                Step::Part(MacroPart::Hold),
                Step::Part(MacroPart::Release),
                Step::Macro("End".into())
            ]
        );
        ms[0] = json!({"name":"Draw","guid":"g","macroType":2,"macroEvents":[{"Type":7,"phase":2,"guid":"child"}]});
        assert_eq!(convert(&lib, &docs, &ms)?.0, lib);
        Ok(())
    }
    #[test]
    fn protected_click_keeps_the_profile_and_an_unbound_macro() -> Result<()> {
        let (mut docs, mut ms) = mouse_records();
        let mut data = example();
        data["mappings"] = json!([
            {"inputID":"LeftClick","outputType":"macroGroup",
             "macroGroup":{"guid":"primary","macroPlaybackOption":"Once"}},
            {"inputID":"LeftClick","isHyperShift":true,"outputType":"keyboardGroup",
             "keyboardGroup":{"key":"KEY_A","modifiers":[]}}
        ]);
        let mut m = ms[0].clone();
        m["name"] = json!("Spare");
        m["guid"] = json!("primary");
        m["appEngine"]["events"][1]["ms"] = json!(55);
        ms.push(m);
        docs[1] = doc("/account/devices/231/profiles/id", data.clone());
        let (lib, report) = convert(&Library::default(), &docs, &ms)?;
        assert!(report.contains("Left click kept"), "{report}");
        assert_eq!(lib.profiles.len(), 1);
        let profile = &lib.profiles[0];
        assert!(!profile.maps.contains_key(&1));
        assert_eq!(profile.maps[&257].value, 4);
        assert_eq!(profile.macro_names.len(), 1);
        assert_eq!(profile.macro_names[&65], "Exact name");
        assert!(lib.macros.iter().any(|m| m.name == "Spare"));
        assert_eq!(convert(&lib, &docs, &ms)?.0, lib);
        let (partial, report) = convert(&Library::default(), &docs, &ms[..1])?;
        assert!(report.contains("could not be imported"), "{report}");
        assert_eq!(partial.profiles, lib.profiles);
        assert_eq!(partial.macros.len(), 1);
        // A conflicting mode on the skipped key cannot invalidate a
        // working assignment to the same macro on the side plate.
        data["mappings"][0]["macroGroup"] = json!({"guid":"g","macroPlaybackOption":"Sequence"});
        docs[1] = doc("/account/devices/231/profiles/id", data);
        assert_eq!(convert(&Library::default(), &docs, &ms)?.0, partial);
        assert!(convert(&Library::default(), &docs, &ms[1..]).is_err());
        Ok(())
    }

    #[test]
    fn separate_assignments_keep_identical_actions_distinct_even_with_a_literal_alias() -> Result<()>
    {
        use crate::bindings::{Sequence, Step};
        let (mut docs, _) = mouse_records();
        let mut data = example();
        let assignment = |key, id| {
            json!({"inputID":key,"outputType":"macroGroup",
            "macroGroup":{"guid":id,"macroPlaybackOption":"Once"}})
        };
        data["sidePanelMappings"] = json!({"12ButtonSide":[
            assignment("KEY_1","a"), assignment("KEY_2","b")
        ]});
        docs[1] = doc("/account/devices/231/profiles/id", data);
        let macros = [("a", "Tap"), ("b", "Tap (2)")].map(|(guid, name)|
            json!({"guid":guid,"name":name,"appEngine":{"events":[{"type":"delay","ms":20}]}}));
        let mut saved = Library::default();
        for (name, delay) in [("Tap", 10), ("Saved", 20)] {
            saved.macros.push(Sequence {
                name: name.into(),
                steps: vec![Step::Delay(delay)],
            });
        }
        for all in [false, true] {
            for explicit in [false, true] {
                let mut choices = reuse::Choices::default();
                if explicit {
                    choices.aliases.insert("Tap (2)".into(), "Saved".into());
                }
                let read = |lib| {
                    fixtures::installed(docs.clone(), macros.to_vec(), Vec::new())
                        .preview(None, lib, None, true, all, &choices)
                        .map(|(lib, _)| lib)
                };
                let imported = read(&saved)?;
                let profile = &imported.profiles[0];
                assert_eq!(
                    profile.macro_names[&64],
                    if explicit { "Saved" } else { "Tap (2)" }
                );
                assert_eq!(profile.macro_names[&65], "Tap (2) (2)");
                assert_eq!(read(&imported)?, imported);
            }
        }
        Ok(())
    }

    #[test]
    fn named_profiles_are_idempotent_and_preserve_hidden_stages() {
        let (docs, ms) = mouse_records();
        let (lib, _) = convert(&Library::default(), &docs, &ms).unwrap();
        assert_eq!(lib.selected[&Target::Mouse], "First");
        let p = &lib.profiles[0];
        assert_eq!(p.stages, [[1800, 1900]]);
        assert_eq!(p.disabled_stages, [[400, 400], [800, 800]]);
        assert_eq!(p.disabled_active, Some(1));
        assert_eq!(p.sleep, 420);
        assert!(p.reel && p.smart && p.game_hz == 8000);
        assert_eq!(p.macro_names[&65], "Exact name");
        assert_eq!(p.maps[&65].count, 1);
        assert_eq!(p.maps[&64].value, 30);
        assert_eq!(p.maps[&320].value, 33);
        assert_eq!(lib, convert(&lib, &docs, &ms).unwrap().0);
        assert!(convert(&lib, &docs, &[]).is_err());
        let mut changed = lib.clone();
        changed.profiles[0].hz = 500;
        let (again, _) = convert(&changed, &docs, &ms).unwrap();
        assert_eq!(again.profiles[0].hz, 500);
        assert_eq!(again.profiles[1].name, "First (2)");
        assert_eq!(again, convert(&again, &docs, &ms).unwrap().0);
    }
    #[test]
    fn flat_panel_mappings_keep_their_plate_and_layer() -> Result<()> {
        let mut data = example();
        data["sidePanelMappings"] =
            json!({"2ButtonSide":[],"6ButtonSide":[],"7ButtonSide":[],"12ButtonSide":[]});
        let key = json!({"inputID":"KEY_1","inputType":"KeyInput","outputType":"macroGroup",
            "macroGroup":{"guid":"g","macroPlaybackOption":"Once","repeatCount":1}});
        let mut pad = key.clone();
        pad["inputType"] = json!("DKMInput");
        data["mappings"] = json!([key, pad,
            {"inputID":"Button4","isHyperShift":true,"outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_4","modifiers":[]}},
            {"inputID":"DKM_SB_210","outputType":"profileNavigationGroup","profileNavigationGroup":{"profileNavigationAssignment":"CycleUp"}}
        ]);
        let p = parse(&data, Target::Mouse)?;
        assert_eq!(p.macro_names[&64], "g");
        assert_eq!(p.macro_names[&80], "g");
        assert_eq!(p.maps[&260].value, 33);
        assert_eq!(p.maps[&128].kind, ActionKind::Profile);
        for pid in [0x67, 0x8f, 0x93, 0xa7, 0xe7] {
            let model = &crate::catalog::PRODUCTS[&pid];
            assert_eq!(input_for(model, &key, None), Some((0, "side-3-KEY_1")));
            assert_eq!(input_for(model, &pad, None), Some((0, "side-2-KEY_1")));
            assert_eq!(input_for(model, &json!({"inputID":"KEY_1"}), None), None);
            assert_eq!(
                input_for(model, &key, Some("12ButtonSide")),
                Some((0, "side-3-KEY_1"))
            );
        }
        data["sidePanelMappings"]["12ButtonSide"] = json!([key]);
        assert!(parse(&data, Target::Mouse).is_err());
        Ok(())
    }

    #[test]
    fn preserve_small_plate_identity_across_import() {
        let mut doc = example();
        doc["sidePanelMappings"]["2ButtonSide"] = json!([
            {"inputID":"Button5","outputType":"macroGroup","macroGroup":{"guid":"sample","macroPlaybackOption":"Toggle"}},
            {"inputID":"Button4","isHyperShift":true,"outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_6","modifiers":[]}}
        ]);
        doc["sidePanelMappings"]["6ButtonSide"] = json!([
            {"inputID":"KEY_6","outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_1","modifiers":[]}}
        ]);
        let p = parse(&doc, Target::Mouse).unwrap();
        assert_eq!(p.macro_names[&5], "sample");
        assert_eq!(p.maps[&260].value, 35);
        assert_eq!(p.maps[&85].value, 30);
        doc["sidePanelMappings"]["2ButtonSide"][0]["inputID"] = json!("KEY_1");
        assert!(parse(&doc, Target::Mouse).is_err());
    }

    #[test]
    fn v3_real_input_names_and_transport_specific_settings() {
        let mut profile = example();
        profile["pollingRate"] = json!(500);
        profile["inGamePollingRate"]["wired"] = json!(1000);
        profile["dpiStages"]["stages"][1]["independent"] = json!(true);
        profile["scrollWheel"]["scrollMode"] = json!("MicroTactile");
        profile["scrollWheel"]["disabledModes"] = json!(["FreeSpin"]);
        profile["mappings"] = json!([
            {"inputID":"DKM_HYPERSHIFT","outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_A","modifiers":["KEY_LEFT_GUI","KEY_RIGHT_SHIFT"]}},
            {"inputID":"DKM_M_106","outputType":"mouseGroup","mouseGroup":{"mouseAssignment":"ScrollModeSwitch"}},
            {"inputID":"DKM_SB_210","isHyperShift":true,"outputType":"sensitivityGroup","sensitivityGroup":{"sensitivityAssignment":"DPI_CycleUp"}},
            {"inputID":"ScrollButton","outputType":"multimediaGroup","multimediaGroup":{"multimediaAssignment":"Play"}},
            {"inputID":"RepeatScrollRight","outputType":"profileNavigationGroup","profileNavigationGroup":{"profileNavigationAssignment":"CycleUp"}},
            {"inputID":"DKM_M_02","outputType":"macroGroup","macroGroup":{"guid":"x","macroPlaybackOption":"Toggle"}},
            {"inputID":"RightClick","outputType":"mouseGroup","mouseGroup":{"mouseAssignment":"RightClick","turboMode":{"isTurbo":true,"keysPerSecond":7}}}
        ]);
        profile["sidePanelMappings"]["12ButtonSide"][1]["keyboardGroup"]["modifiers"] =
            json!(["KEY_LEFT_CTRL"]);
        let p = parse(&profile, Target::Mouse).unwrap();
        assert_eq!(p.rates(WIRED), [500, 1000]);
        assert_eq!(p.rates(DOCK), [1000, 8000]);
        assert_eq!(p.split_xy, [false, true]);
        assert_eq!((p.mode, p.enabled), (2, 5));
        assert_eq!(p.maps[&57].mods, 0x28);
        assert_eq!(p.maps[&320].mods, 1);
        assert_eq!(p.maps[&106].kind, ActionKind::WheelMode);
        assert_eq!(p.maps[&384].kind, ActionKind::Dpi);
        assert_eq!(p.maps[&3].value, 0xcd);
        assert_eq!(p.maps[&53].value, 4);
        assert_eq!(p.macro_names[&12], "x");
        assert_eq!(
            (p.maps[&2].kind, p.maps[&2].count),
            (ActionKind::TurboMouse, 7)
        );
        p.validate(route(WIRED)).unwrap();
        p.validate(route(DOCK)).unwrap();
        profile["scrollWheel"]["scrollMode"] = json!("Tactile");
        profile["scrollWheel"]["disabledModes"] = json!(["MicroTactile"]);
        assert_eq!(parse(&profile, Target::Mouse).unwrap().enabled, 3);
        profile["mappings"][0]["inputID"] = json!("LeftClick");
        assert!(
            !parse(&profile, Target::Mouse)
                .unwrap()
                .maps
                .contains_key(&1)
        );
        profile["mappings"][0]["isHyperShift"] = json!("invalid");
        assert!(parse(&profile, Target::Mouse).is_err());
    }

    #[test]
    fn import_quick_effects_using_synapse_ids() {
        let mut data = example();
        data["brightness"]["isEnabled"] = json!(false);
        let effect = |id: u8, settings: Value, target| {
            let mut p = data.clone();
            p["quickEffects"] = json!({"selectedEffectId":id,"selectedEffectSetting":settings});
            effects::light(&p, target)
        };
        let one = effect(
            2,
            json!({"color1":"#123456","color2":"no-color"}),
            Target::Mouse,
        )
        .unwrap();
        assert_eq!((one.effect, one.random, one.rgb), (2, false, [18, 52, 86]));
        assert!(one.disabled);
        assert_eq!(one.level, 25);
        let dual = effect(
            2,
            json!({"color1":"#00ff00","color2":"#ABCDEF"}),
            Target::Mouse,
        )
        .unwrap();
        assert_eq!((dual.effect, dual.alt), (6, [171, 205, 239]));
        let random = effect(2, json!({"isRandom":true}), Target::Mouse).unwrap();
        assert!(random.random);
        let wave = effect(4, json!({"direction":2}), Target::Dock).unwrap();
        assert!(wave.reverse);
        assert!(effect(4, json!({"direction":2}), Target::Mouse).is_err());
        let reactive = effect(5, json!({"color1":"#010203","duration":3}), Target::Mouse).unwrap();
        assert_eq!((reactive.speed, reactive.rgb), (3, [1, 2, 3]));
        assert!(effect(5, json!({"duration":3}), Target::Dock).is_err());
        assert!(effect(6, json!({}), Target::Mouse).is_err()); // Ripple, not dual breathing.
    }

    #[test]
    fn vendor_profile_cannot_be_confused_with_live_hardware() -> Result<()> {
        let mut data = example();
        data["name"] = json!("On mouse");
        data["sidePanelMappings"] = json!({});
        let docs = [
            json!({"path":"/account/devices/231/profiles/","common":{"itemsMap":{"id":true}}}),
            doc("/account/devices/231/profiles/id", data),
        ];
        let (lib, _) = convert(&Library::default(), &docs, &[])?;
        assert_eq!(lib.profiles[0].name, "On mouse (imported)");
        Ok(())
    }

    #[test]
    fn mixed_batch_keeps_valid_profiles_and_reports_partial_imports() {
        let mut bad = example();
        bad["guid"] = json!("bad");
        bad["name"] = json!("Broken");
        bad["sidePanelMappings"]["12ButtonSide"][0]["macroGroup"]["guid"] = json!("unknown");
        let mut good = example();
        good["quickEffects"]["selectedEffectId"] = json!(99);
        good["sidePanelMappings"] = json!({});
        let docs = vec![
            json!({"path":"/one/devices/231/profiles/","common":{"itemsMap":{"bad":true,"id":true,"missing":true}}}),
            doc("/one/devices/231/profiles/bad", bad),
            doc("/one/devices/231/profiles/id", good),
            doc(
                "/two/devices/231/main.json",
                json!({"calibration":{"smartTracking":{"isAsymmetric":false,"trackingDistance":1}}}),
            ),
            doc(
                "/one/devices/231/main.json",
                json!({"productId":231,"calibration":{"smartTracking":{"isAsymmetric":false,"trackingDistance":2,"liftOffDistance":13,"landingDistance":12}}}),
            ),
        ];
        let (lib, report) = convert(&Library::default(), &docs, &[]).unwrap();
        assert!(
            report.contains("Skipped lighting")
                && report.contains("Broken")
                && report.contains("Incomplete profile index")
        );
        assert_eq!(lib.profiles.len(), 1);
        let p = &lib.profiles[0];
        assert!(p.lights.is_empty());
        assert!(p.has_tracking);
        assert_eq!(p.tracking_standard, Some(50));
        assert_eq!(p.tracking_asym, Some([46, 46]));
        assert_eq!(p.tracking.lift, 50);
        assert!(!parse(&example(), Target::Mouse).unwrap().has_tracking);
    }

    #[test]
    fn replacing_profile_resets_other_plate_keys() {
        let mut doc = example();
        let original = parse(&doc, Target::Mouse).unwrap();
        doc["sidePanelMappings"]["12ButtonSide"] = json!([]);
        let replacement = parse(&doc, Target::Mouse).unwrap();
        assert_eq!(original.maps[&65].kind, ActionKind::MacroRepeat);
        assert_eq!(
            replacement.maps[&65].encode().unwrap(),
            [2, 2, 0, 31, 0, 0, 0]
        );
        assert_eq!(replacement.maps[&75].value, 46);
        doc["mappings"] = json!([{"unsupported":true}]);
        assert!(parse(&doc, Target::Mouse).is_err());
    }
}

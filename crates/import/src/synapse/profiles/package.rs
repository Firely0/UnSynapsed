//! Portable Synapse 4 profile documents. These are local JSON files.
//! Decode only the explicit profile and macro records. The vendor's
//! per-record checksum detects corruption, it does not authenticate a file.
use super::*;
use crate::synapse::json::{Budget, TooLarge};
use crate::{
    catalog::PRODUCTS,
    profile_file::{Choice, Options},
};
use base64::prelude::*;
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Deserialize)]
struct Document {
    #[serde(rename = "productId")]
    product_id: u16,
    profiles: Vec<Envelope>,
    #[serde(default)]
    macros: Vec<Envelope>,
}
#[derive(Deserialize)]
struct Envelope {
    name: String,
    payload: String,
    hash: String,
}

// Count entries without allocating a String for each envelope field.
// The macro-only picker is independent of the profile list.
fn check_counts(data: &[u8], profiles: bool) -> Result<()> {
    use serde::de::IgnoredAny;
    #[derive(Deserialize)]
    struct Counts<'a> {
        #[serde(borrow)]
        profiles: Option<&'a serde_json::value::RawValue>,
        #[serde(default)]
        macros: Vec<IgnoredAny>,
    }
    let counts: Counts<'_> = serde_json::from_slice(data)?;
    ensure!(counts.macros.len() <= 4096, "Too many macros");
    if profiles {
        let rows = counts.profiles.context("Invalid number of profiles")?;
        let count = serde_json::from_str::<Vec<IgnoredAny>>(rows.get())?.len();
        ensure!(
            (1..=crate::profile_file::MAX_PROFILES).contains(&count),
            "Invalid number of profiles"
        );
    }
    Ok(())
}

impl Envelope {
    fn unpack(self, budget: &mut Budget) -> Result<Value> {
        ensure!(
            !self.name.trim().is_empty() && self.name.len() <= 512 && !self.name.contains('\0'),
            "Invalid name"
        );
        let encoded = self
            .payload
            .trim_end_matches('=')
            .replace('-', "+")
            .replace('_', "/");
        let bytes = BASE64_STANDARD_NO_PAD.decode(encoded)?;
        budget.check(&bytes)?;
        let mut obj: serde_json::Map<String, Value> = serde_json::from_slice(&bytes)?;
        obj.remove("hash");
        obj.remove("gamemode");
        let canonical = serde_json_canonicalizer::to_vec(&obj)?;
        ensure!(
            format!("{:x}", md5::compute(canonical)) == self.hash,
            "Checksum mismatch for “{}”",
            self.name
        );
        obj.remove("appEngine");
        obj.insert("name".to_string(), Value::String(self.name));
        let data = Value::Object(obj);
        ensure!(
            data["guid"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 256 && !s.contains('\0')),
            "Missing binding identifier"
        );
        Ok(data)
    }
}

#[test]
fn envelope_counts_precede_decoding_and_macro_only_reads_stay_independent() -> Result<()> {
    let invalid = serde_json::json!({"profiles": vec![0; 513], "macros": []});
    let bytes = serde_json::to_vec(&invalid)?;
    assert_eq!(
        check_counts(&bytes, true).unwrap_err().to_string(),
        "Invalid number of profiles"
    );
    check_counts(&bytes, false)?;
    let macros = serde_json::json!({"macros":vec![0;4097]});
    assert_eq!(
        check_counts(&serde_json::to_vec(&macros)?, false)
            .unwrap_err()
            .to_string(),
        "Too many macros"
    );
    let mut budget = Budget::default();
    budget.charge(super::super::store::LIMIT - 20)?;
    let entry = Envelope {
        name: "Shared".into(),
        payload: BASE64_STANDARD_NO_PAD.encode(b"[1,2]"),
        hash: String::new(),
    };
    assert!(entry.unpack(&mut budget).unwrap_err().is::<TooLarge>());
    Ok(())
}

#[derive(Clone)]
pub struct Package {
    // A transport-specific catalog editor can share the same model key
    // used by the dedicated editor. The source determines which one.
    editor: u16,
    profiles: Vec<Value>,
    macros: Vec<Value>,
}
fn groups(data: &mut Value, mut visit: impl FnMut(&mut Vec<Value>)) {
    if let Some(rows) = data.get_mut("mappings").and_then(Value::as_array_mut) {
        visit(rows);
    }
    if let Some(panels) = data
        .get_mut("sidePanelMappings")
        .and_then(Value::as_object_mut)
    {
        for rows in panels.values_mut().filter_map(Value::as_array_mut) {
            visit(rows);
        }
    }
    if let Some(maps) = data.get_mut("keymaps").and_then(Value::as_array_mut) {
        for m in maps {
            if let Some(rows) = m.get_mut("mappings").and_then(Value::as_array_mut) {
                visit(rows);
            }
        }
    }
}
fn reference(row: &Value, model: u16) -> Option<&str> {
    // Sensor macro destinations have to be chosen again locally. Keep
    // the inert review even when the package omits a referenced macro.
    if model == stand::MODEL && stand::side(row).is_some() {
        return None;
    }
    let row = if matches!(model, WIRED | DOCK) {
        row
    } else {
        catalog_action(row)?
    };
    if row["outputType"] != "macroGroup" {
        return None;
    }
    row["macroGroup"]["guid"].as_str().filter(|s| !s.is_empty())
}

fn keep_assignment(row: &mut Value, model: u16, skip: &BTreeSet<&str>) -> bool {
    if reference(row, model).is_none_or(|id| !skip.contains(id)) {
        return true;
    }
    if matches!(model, WIRED | DOCK) || row["inputType"] != "AnalogInput" {
        return false;
    }
    // Actuation and rapid trigger can share the same row as the assignment.
    // Omit just the macro, leaving settings and the second depth intact.
    let action = if row.get("mapping").is_some() {
        &mut row["mapping"][0]
    } else {
        row
    };
    if let Some(fields) = action.as_object_mut() {
        fields.remove("macroGroup");
        fields.insert("outputType".into(), Value::from("defaultGroup"));
    }
    true
}

// Installed and share-file previews use the same assignment walk. In
// particular, a keymap and a removable plate can both reference one macro.
pub(super) fn references(data: &mut Value, pid: u16) -> BTreeSet<String> {
    let mut refs = BTreeSet::new();
    groups(data, |rows| {
        for r in rows {
            if let Some(id) = reference(r, pid) {
                refs.insert(id.to_string());
            }
        }
    });
    refs
}

pub(super) fn apply_assignments(data: &mut Value, pid: u16, choice: &Choice) {
    let skip = choice.omissions();
    if !skip.is_empty() {
        groups(data, |rows| {
            rows.retain_mut(|row| keep_assignment(row, pid, &skip))
        });
    }
}

fn unpack_macros(
    entries: Vec<Envelope>,
    options: &mut Options,
    for_profiles: bool,
    budget: &mut Budget,
) -> Result<(Vec<Value>, BTreeMap<String, String>)> {
    let mut macros = Vec::new();
    let mut names = BTreeMap::new();
    for (i, entry) in entries.into_iter().enumerate() {
        let mut m = match entry.unpack(budget) {
            Ok(m) => m,
            Err(e) if e.is::<TooLarge>() => return Err(e),
            Err(e) => {
                options
                    .warnings
                    .push(format!("Skipped macro {} · {e:#}", i + 1));
                continue;
            }
        };
        let id = m["guid"].as_str().unwrap().to_owned();
        ensure!(
            names
                .insert(id, m["name"].as_str().unwrap().to_owned())
                .is_none()
                || !for_profiles,
            "Ambiguous macro identifier"
        );
        for k in [
            "sourceScreen",
            "sourceScale",
            "sourceOrigin",
            "playbackTiming",
            "legacyWheel",
        ] {
            m.as_object_mut().unwrap().remove(k);
        }
        let Some(rows) = m["macroEvents"].as_array() else {
            ensure!(!for_profiles, "Missing macro rows");
            // Keep the identifier and name reserved, even when another
            // record with the same name would otherwise be a valid target.
            macros.push(m);
            continue;
        };
        ensure!(rows.len() <= 100_000, "Too many editor rows");
        for row in rows {
            use super::super::editor_rows::natural;
            use crate::bindings::motion::Space;
            let kind = natural(&row["Type"]).ok();
            if kind == Some(3) {
                let mode = &m["macroEvents"][0]["recordProfile"]["mmtSetting"];
                let space = match natural(mode).ok() {
                    Some(1) => Space::Screen,
                    Some(2) => Space::Window,
                    Some(3) => Space::Start,
                    _ if mode.is_null() => Space::Screen,
                    _ => continue, // the decoder will report this row
                };
                options.movement = true;
                options.assume_screen |= mode.is_null();
                if !options.spaces.contains(&space) {
                    options.spaces.push(space);
                }
            }
            if kind == Some(2)
                && matches!(natural(&row["MouseEvent"]["MouseButton"]).ok(), Some(6 | 7))
                && row["MouseEvent"]["State"].is_null()
            {
                options.wheel = true;
            }
        }
        macros.push(m);
    }

    Ok((macros, names))
}

pub(in crate::synapse) fn suggest_display(options: &mut Options) {
    if options.movement {
        let view = super::super::xml::movement::Canvas::local();
        options.target_screen = view.screen;
        options.screen = view.screen.unwrap_or_default();
        options.scale = view.scale;
    }
}

// The Macro picker can recover macros from a share file without importing
// profiles for the source device or applying any of their assignments.
pub(in crate::synapse) fn macro_records(
    bytes: &[u8],
    options: &mut Options,
) -> Result<(Vec<Value>, usize)> {
    #[derive(Deserialize)]
    struct MacroFile {
        macros: Vec<Envelope>,
    }
    check_counts(bytes, false)?;
    let doc: MacroFile = serde_json::from_slice(bytes)?;
    let count = doc.macros.len();
    let (macros, _) = unpack_macros(doc.macros, options, false, &mut Budget::default())?;
    if options.wheel {
        options
            .warnings
            .push("Check wheel directions in the editor.".to_owned());
    }
    let skipped = count - macros.len();
    Ok((macros, skipped))
}

// Share envelopes contain editor rows. The author cannot force a custom
// origin, wheel layout, conversion scale or generated compatibility timeline.
pub(in crate::synapse) fn apply_choices(macros: &mut [Value], options: &Options) -> Result<()> {
    for m in macros {
        if options.movement {
            ensure!(
                options.valid_geometry(),
                "Check the source screen size and scaling"
            );
            m["sourceScreen"] = serde_json::to_value(options.screen)?;
            m["sourceScale"] = Value::from(options.scale);
            m["sourceOrigin"] = serde_json::to_value(options.source_origin)?;
        }
        m["legacyWheel"] = Value::Bool(options.legacy);
        m["playbackTiming"] = Value::Bool(options.timing);
    }
    Ok(())
}

impl Package {
    pub(crate) fn editor(&self) -> u16 {
        self.editor
    }

    pub fn open(data: &[u8], options: &mut Options) -> Result<Self> {
        check_counts(data, true)?;
        let doc: Document = serde_json::from_slice(data)?;
        let pid = crate::profile_file::editor_pid(doc.product_id)
            .context("This file targets an unknown device")?;
        let product = PRODUCTS
            .get(&pid)
            .context("This file targets an unknown device")?;
        ensure!(
            matches!(pid, WIRED | DOCK) || can_import(product),
            "This model has no readable profile fields"
        );
        options.model = product.model;
        let mut profiles = Vec::new();
        let mut budget = Budget::default();
        let (macros, names) = unpack_macros(doc.macros, options, true, &mut budget)?;
        let mut seen = BTreeSet::new();
        for (i, entry) in doc.profiles.into_iter().enumerate() {
            let mut data = match entry.unpack(&mut budget).and_then(records::validated) {
                Ok(d) => d,
                Err(e) if e.is::<TooLarge>() => return Err(e),
                Err(e) => {
                    options
                        .warnings
                        .push(format!("Skipped profile {} · {e:#}", i + 1));
                    continue;
                }
            };
            ensure!(
                seen.insert(data["guid"].as_str().unwrap().to_owned()),
                "Duplicate profile identifier"
            );
            let mut choice = Choice::new(data["name"].as_str().unwrap());
            for key in references(&mut data, pid) {
                if let Some(name) = names.get(&key) {
                    choice.add(&key, name);
                } else {
                    options.warnings.push(format!(
                        "{} · missing macro. Its assignment will be omitted.",
                        choice.name
                    ));
                    choice.missing.insert(key);
                }
            }
            options.rows.push(choice);
            profiles.push(data);
        }
        ensure!(
            !profiles.is_empty(),
            "No readable profiles. {}",
            options.warnings.join("\n")
        );
        suggest_display(options);
        Ok(Self {
            editor: pid,
            profiles,
            macros,
        })
    }
    pub fn merge(
        self,
        options: &Options,
        lib: &Library,
        choices: &reuse::Choices,
    ) -> Result<(Library, String)> {
        self.merge_reviewed(options, lib, choices, None)
    }
    pub(crate) fn merge_reviewed(
        mut self,
        options: &Options,
        lib: &Library,
        choices: &reuse::Choices,
        review: Option<&mut FieldReview>,
    ) -> Result<(Library, String)> {
        let mut records = Vec::new();
        for (mut data, choice) in self.profiles.into_iter().zip(&options.rows) {
            if !choice.enabled {
                continue;
            }
            apply_assignments(&mut data, self.editor, choice);
            records.push(records::Record {
                scope: Default::default(),
                data,
                active: false,
            });
        }
        ensure!(!records.is_empty(), "Select at least one profile");
        apply_choices(&mut self.macros, options)?;
        let mut batch = Batch::new(lib, choices);
        batch.fields = review;
        let pid = self.editor;
        batch.links.register(pid, &records);
        if matches!(pid, WIRED | DOCK) {
            let target = if pid == WIRED {
                Target::Mouse
            } else {
                Target::Dock
            };
            merge_target(pid, target, &records, &self.macros, &mut batch);
        } else {
            let p = PRODUCTS.get(&pid).context("Unknown product")?;
            merge_catalog(p, &records, &self.macros, &mut batch)?;
        }
        batch.links_done()?;
        batch.session.verify()?;
        ensure!(
            batch.accepted > 0,
            "No supported profiles. {}",
            batch.warnings.join("\n")
        );
        for m in &self.macros {
            if let Some(name) = batch.names.get(m["guid"].as_str().unwrap())
                && m["name"] != *name
            {
                batch
                    .renamed
                    .push(format!("Macro · {} → {name}", m["name"].as_str().unwrap()));
            }
        }
        batch.renamed.extend(batch.warnings);
        Ok((batch.out, batch.renamed.join("\n")))
    }
}

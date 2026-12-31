//! Enumerate live records within the same device and account as their index.
//! Reject malformed profiles individually, never select an entry by name alone.
use super::*;
use crate::synapse::{
    json::{Budget, TooLarge},
    sources::MAX_FILES,
};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Intake {
    budget: Budget,
    profiles: usize,
}

type Paths<'a> = BTreeMap<&'a str, Option<&'a Value>>;

pub(super) struct Record {
    // Intake scope only. Never copy the account path to the local library.
    pub scope: std::sync::Arc<str>,
    pub data: Value,
    pub active: bool,
}

pub(super) fn summary(warnings: &[String]) -> String {
    match warnings.len() {
        0 => String::new(),
        1 => format!("\n1 import warning\n{}", warnings[0]),
        n => format!("\n{n} import warnings\n{}", warnings.join("\n")),
    }
}

fn payload(node: &Value) -> Result<String> {
    #[derive(Deserialize)]
    struct Envelope {
        payload: Option<String>,
    }
    let raw = node["common"]["body"]
        .as_str()
        .context("Missing profile body")?;
    serde_json::from_str::<Envelope>(raw)?
        .payload
        .context("Missing profile payload")
}

fn body(node: &Value, budget: &mut Budget) -> Result<Value> {
    let text = payload(node)?;
    budget.check(text.as_bytes())?;
    Ok(serde_json::from_str(&text)?)
}

fn decode(paths: &Paths<'_>, root: &str, id: &str, budget: &mut Budget) -> Result<Value> {
    let path = format!("{root}{id}");
    let node = paths
        .get(path.as_str())
        .context("Incomplete profile index")?
        .context("Duplicate profile identifier")?;
    let data = body(node, budget)?;
    ensure!(data["guid"] == id, "Inconsistent profile ID");
    validated(data)
}
pub(super) fn validated(data: Value) -> Result<Value> {
    ensure!(
        data["name"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.len() <= 512 && !s.contains('\0')),
        "Invalid profile name"
    );
    ensure!(
        data["mappings"].is_null() || data["mappings"].is_array(),
        "Invalid button list"
    );
    ensure!(
        data["sidePanelMappings"].is_null()
            || data["sidePanelMappings"]
                .as_object()
                .is_some_and(|panels| panels.values().all(Value::is_array)),
        "Invalid button panels"
    );
    Ok(data)
}

// A device's metadata is keyed by unit. An installed archive may have
// several units, and the importer has no verified unit to match against.
// Keep only their choices in memory. A serial is never a profile identity.
fn active_ids(paths: &Paths<'_>, device: &str) -> Option<BTreeSet<String>> {
    #[derive(Deserialize)]
    struct Metadata {
        #[serde(rename = "activeProfileGuid")]
        id: String,
    }
    let folder = format!("{device}deviceMetadatas/");
    let index = match paths.get(folder.as_str()) {
        Some(None) => return None,
        Some(Some(node)) => node["common"]["itemsMap"].as_object(),
        None => None,
    };
    let mut active = BTreeSet::new();
    for (&path, &entry) in paths.range(folder.as_str()..) {
        let Some(unit) = path.strip_prefix(&folder) else {
            break;
        };
        if unit.is_empty()
            || unit.contains('/')
            || index.is_some_and(|m| m.get(unit) != Some(&Value::Bool(true)))
        {
            continue;
        }
        if let Ok(text) = payload(entry?)
            && let Ok(data) = serde_json::from_str::<Metadata>(&text)
            && !data.id.is_empty()
        {
            active.insert(data.id);
        }
    }
    Some(active)
}

fn has_rows(docs: &[Value], folder: &str) -> bool {
    docs.iter()
        .any(|doc| doc["path"].as_str().is_some_and(|s| s.contains(folder)))
}

/// Prefer a distinct editor's own index, even if empty or damaged. Older
/// stores expose only a model index. In that case the user can still open
/// it from the Bluetooth editor, but automatic import never duplicates it.
pub(super) fn source(docs: &[Value], editor: u16) -> u16 {
    let Some(model) = Product::catalog_model(editor).filter(|&id| id != editor) else {
        return editor;
    };
    let suffix = format!("/devices/{editor}/profiles/");
    if has_rows(docs, &suffix) {
        editor
    } else {
        model
    }
}

pub(super) fn read(
    docs: &[Value],
    pid: u16,
    warnings: &mut Vec<String>,
    intake: &mut Intake,
) -> Result<Vec<Record>> {
    let mut records = Vec::new();
    let device = format!("/devices/{pid}/");
    let suffix = format!("{device}profiles/");
    // Index paths once for this device. A repeated index is reviewable
    // and keeps switch references ambiguous even if the user chooses one
    // copy. A repeated body has no safe way to identify the right copy.
    let mut paths = Paths::new();
    let mut folders = BTreeMap::new();
    for doc in docs {
        if let Some(path) = doc["path"].as_str().filter(|s| s.contains(&device)) {
            if path.ends_with(&suffix) {
                let roots = folders.entry(path).or_insert_with(Vec::new);
                if let Some(ids) = doc["common"]["itemsMap"].as_object() {
                    roots.push(ids);
                } else {
                    warnings.push(format!("Skipped {pid:04X} · missing profile index"));
                }
                continue;
            }
            paths
                .entry(path)
                .and_modify(|node| *node = None)
                .or_insert(Some(doc));
        }
    }
    if folders.is_empty() && paths.keys().any(|k| k.contains(&suffix)) {
        warnings.push(format!("Skipped {pid:04X} · missing profile index"));
    }
    // Stable rename-on-conflict order, even for two roots with the same
    // profile GUIDs and names. A GUID is scoped to its account and model.
    let mut choices = 0;
    let mut ambiguous = false;
    for (root, indices) in folders {
        if indices.is_empty() {
            continue;
        }
        let scope: std::sync::Arc<str> = root.strip_suffix(&suffix).unwrap().into();
        let device = root.strip_suffix("profiles/").unwrap();
        let active = active_ids(&paths, device).unwrap_or_else(|| {
            ambiguous = true;
            BTreeSet::new()
        });
        choices += active.len();
        ambiguous |= indices.len() > 1 && !active.is_empty();
        // Device-wide calibration, power and sound settings live in main.json
        // beside profiles/. Per-profile values always take precedence.
        let path = format!("{device}main.json");
        let shared = match paths.get(path.as_str()) {
            Some(Some(node)) => match body(node, &mut intake.budget) {
                Ok(d) if d["productId"].is_null() || d["productId"] == pid => Some(d),
                Err(e) if e.is::<TooLarge>() => return Err(e),
                _ => None,
            },
            _ => None,
        };
        for (id, live) in indices.into_iter().flatten() {
            if live != true {
                continue;
            }
            ensure!(intake.profiles < MAX_FILES, "Invalid number of profiles");
            intake.profiles += 1;
            match decode(&paths, root, id, &mut intake.budget) {
                Ok(mut data) => {
                    if pid == 708
                        && let Some(shared) = &shared
                    {
                        // Pro Type Ergo keeps shared settings above the app profiles.
                        for k in [
                            "brightness",
                            "switchOffLighting",
                            "quickEffects",
                            "gamingMode",
                            "pollingRate",
                            "pollingRateWireless",
                            "functionKeyPrimary",
                        ] {
                            if data.get(k).is_none()
                                && let Some(value) = shared.get(k)
                            {
                                intake.budget.inherit(k, value)?;
                                data[k] = value.clone();
                            }
                        }
                    }
                    if let Some(shared) = &shared {
                        for k in [
                            "calibration",
                            "powerSaving",
                            "powerSavingValue",
                            "lowPowerMode",
                            "lowBatteryEffects",
                            "dimLighting",
                            "configurableVoicePrompt",
                            "audioVoicePromptControl",
                            "micSideTone",
                            "micVolume",
                            "volume",
                            "notDisturb",
                        ] {
                            if data.get(k).is_none()
                                && let Some(v) = shared.get(k)
                            {
                                intake.budget.inherit(k, v)?;
                                data[k] = v.clone();
                            }
                        }
                    }
                    records.push(Record {
                        scope: scope.clone(),
                        data,
                        active: active.contains(id),
                    });
                }
                Err(e) if e.is::<TooLarge>() => return Err(e),
                Err(e) => warnings.push(format!("Skipped {pid:04X} profile · {e:#}")),
            }
        }
    }
    if ambiguous || choices > 1 || choices == 1 && !records.iter().any(|r| r.active) {
        for record in &mut records {
            record.active = false;
        }
        warnings.push(format!(
            "{pid:04X} · Active profile unclear. Check the selection after import."
        ));
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{convert, doc, example};
    use super::*;
    use serde_json::json;

    const CATALOG: u16 = 0xa7;

    #[test]
    fn shared_fields_are_charged_for_each_copy_but_explicit_overrides_do_not_expand() -> Result<()>
    {
        for (pid, field) in [(CATALOG, "powerSaving"), (708, "quickEffects")] {
            let base = format!("/account/devices/{pid}/");
            let shared = json!({"steps": ["x".repeat(1300)]});
            let mut docs = [
                json!({"path":format!("{base}profiles/"),"common":{"itemsMap":{"a":true, "b":true}}}),
                doc(&format!("{base}main.json"), json!({(field):shared})),
                doc(
                    &format!("{base}profiles/a"),
                    json!({"guid":"a","name":"First"}),
                ),
                doc(
                    &format!("{base}profiles/b"),
                    json!({"guid":"b","name":"Second"}),
                ),
            ];
            let limited = |docs: &[Value]| -> Result<Vec<Record>> {
                let mut intake = Intake::default();
                intake.budget.charge(store::LIMIT - 4096)?;
                read(docs, pid, &mut vec![], &mut intake)
            };
            assert!(limited(&docs).err().unwrap().is::<TooLarge>());
            docs[3] = doc(
                &format!("{base}profiles/b"),
                json!({"guid":"b","name":"Second",(field):false}),
            );
            let rows = limited(&docs)?;
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].data[field], shared);
            assert_eq!(rows[1].data[field], false);
        }
        Ok(())
    }

    #[test]
    fn duplicate_installed_paths_cannot_select_a_profile_or_silently_win() -> Result<()> {
        let original = source("test", &["a"], "KEY_A");
        let mut capped = Intake {
            profiles: MAX_FILES - 1,
            ..Default::default()
        };
        assert!(read(&original, CATALOG, &mut Vec::new(), &mut capped).is_err());
        for (tail, count) in [
            ("profiles/", 4),
            ("profiles/a", 1),
            ("deviceMetadatas/private-unit-0", 2),
        ] {
            let mut docs = original.clone();
            let key = format!("/test/devices/{CATALOG}/{tail}");
            let node = docs.iter().find(|doc| doc["path"] == key).unwrap().clone();
            docs.push(node);
            for _ in 0..2 {
                docs.reverse();
                let mut notes = Vec::new();
                let rows = read(&docs, CATALOG, &mut notes, &mut Intake::default())?;
                assert_eq!(rows.len(), count);
                assert!(rows.iter().all(|r| !r.active));
                assert!(!notes.is_empty());
            }
        }
        let path = format!("/test/devices/{CATALOG}/main.json");
        let mut docs = original;
        docs.push(doc(&path, json!({"volume": 11})));
        docs.push(doc(&path, json!({"volume": 13})));
        let rows = read(&docs, CATALOG, &mut vec![], &mut Intake::default())?;
        assert!(rows.iter().all(|r| r.data.get("volume").is_none()));
        Ok(())
    }

    fn source(root: &str, units: &[&str], first: &str) -> Vec<Value> {
        let mut rows = Vec::new();
        for pid in [CATALOG, WIRED] {
            let path = format!("/{root}/devices/{pid}");
            rows.push(json!({"path":format!("{path}/profiles/"),
                "common":{"itemsMap":{"a":true,"b":true}}}));
            for (id, name, key) in [("a", "Paper", first), ("b", "Slate", "KEY_B")] {
                let mut data = example();
                data["guid"] = json!(id);
                data["name"] = json!(name);
                data["sidePanelMappings"] = json!({});
                data["mappings"] = json!([{"inputID":"ScrollButton","outputType":"keyboardGroup",
                    "keyboardGroup":{"key":key,"modifiers":[]}}]);
                rows.push(doc(&format!("{path}/profiles/{id}"), data));
            }
            for (n, id) in units.iter().enumerate() {
                rows.push(doc(
                    &format!("{path}/deviceMetadatas/private-unit-{n}"),
                    json!({"activeProfileGuid":id}),
                ));
            }
        }
        rows
    }

    fn check_ambiguous(mut rows: Vec<Value>) -> Result<Library> {
        let (mut lib, notes) = convert(&Library::default(), &rows, &[])?;
        assert_eq!(
            notes.matches("Active profile unclear").count(),
            2,
            "{notes}"
        );
        assert!(!notes.contains("private-unit"));
        assert!(!notes.contains("private-account"));
        assert!(!serde_json::to_string(&lib)?.contains("private-unit"));
        assert!(!lib.selected.contains_key(&Target::Mouse));
        let profiles = &lib.products[&CATALOG];
        assert_eq!(profiles.selected, "Default");
        for name in ["Paper", "Slate"] {
            assert!(
                lib.profiles
                    .iter()
                    .any(|p| p.target == Target::Mouse && p.name == name)
            );
            assert!(profiles.entries.contains_key(name));
        }
        rows.reverse();
        assert_eq!(
            convert(&Library::default(), &rows, &[])?,
            (lib.clone(), notes)
        );
        lib.selected.insert(Target::Mouse, "Slate".into());
        lib.products.get_mut(&CATALOG).unwrap().selected = "Paper".into();
        assert_eq!(convert(&lib, &rows, &[])?.0, lib);
        Ok(lib)
    }

    #[test]
    fn two_units_do_not_seed_either_editor_when_they_disagree() -> Result<()> {
        check_ambiguous(source("private-account", &["a", "b"], "KEY_A"))?;
        check_ambiguous(source("private-account", &["missing"], "KEY_A"))?;
        Ok(())
    }

    #[test]
    fn distinct_accounts_scope_even_identical_guids_and_keep_rename_order() -> Result<()> {
        let mut rows = source("private-account-a", &["a"], "KEY_A");
        rows.extend(source("private-account-b", &["b"], "KEY_A"));
        check_ambiguous(rows)?;
        let mut rows = source("private-account-a", &["a"], "KEY_A");
        rows.extend(source("private-account-b", &["a"], "KEY_C"));
        let lib = check_ambiguous(rows)?;
        assert!(lib.products[&CATALOG].entries.contains_key("Paper (2)"));
        assert!(lib.profiles.iter().any(|p| p.name == "Paper (2)"));
        Ok(())
    }

    #[test]
    fn agreeing_units_seed_once_and_deleted_metadata_does_not_vote() -> Result<()> {
        for deleted in [false, true] {
            let mut rows = source(
                "private-account",
                &["b", if deleted { "a" } else { "b" }],
                "KEY_A",
            );
            for pid in [CATALOG, WIRED] {
                let base = format!("/private-account/devices/{pid}/deviceMetadatas/");
                rows.push(doc(
                    &format!("{base}nested/child"),
                    json!({"activeProfileGuid":"a"}),
                ));
                if deleted {
                    rows.push(json!({"path":base, "common":{"itemsMap":{"private-unit-0":true,"private-unit-1":false}}}));
                }
            }
            rows.reverse();
            let (lib, notes) = convert(&Library::default(), &rows, &[])?;
            assert!(!notes.contains("Active profile unclear"));
            assert_eq!(lib.selected[&Target::Mouse], "Slate");
            assert_eq!(lib.products[&CATALOG].selected, "Slate");
        }
        Ok(())
    }
}

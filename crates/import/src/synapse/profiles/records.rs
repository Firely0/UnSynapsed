//! Enumerate live records within the same device and account as their index.
//! Reject malformed profiles individually, never select an entry by name alone.
use super::*;
use std::collections::BTreeSet;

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

fn decode(docs: &[Value], root: &str, id: &str) -> Result<Value> {
    let path = format!("{root}{id}");
    let mut rows = docs.iter().filter(|d| d["path"] == path);
    let data = body(rows.next().context("Incomplete profile index")?)?;
    ensure!(rows.next().is_none(), "Ambiguous profile ID");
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
fn active_ids(docs: &[Value], device: &str) -> BTreeSet<String> {
    let folder = format!("{device}deviceMetadatas/");
    let index = docs
        .iter()
        .find(|d| d["path"] == folder)
        .and_then(|d| d["common"]["itemsMap"].as_object());
    docs.iter()
        .filter_map(|d| {
            let unit = d["path"].as_str()?.strip_prefix(&folder)?;
            if unit.is_empty()
                || unit.contains('/')
                || index.is_some_and(|m| m.get(unit) != Some(&Value::Bool(true)))
            {
                return None;
            }
            let data = body(d).ok()?;
            data["activeProfileGuid"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .collect()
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

pub(super) fn read(docs: &[Value], pid: u16, warnings: &mut Vec<String>) -> Vec<Record> {
    let mut records = Vec::new();
    let suffix = format!("/devices/{pid}/profiles/");
    let mut folders = docs
        .iter()
        .filter(|d| d["path"].as_str().is_some_and(|s| s.ends_with(&suffix)))
        .collect::<Vec<_>>();
    if folders.is_empty() && has_rows(docs, &suffix) {
        warnings.push(format!("Skipped {pid:04X} · missing profile index"));
    }
    // Stable rename-on-conflict order, even for two roots with the same
    // profile GUIDs and names. A GUID is scoped to its account and model.
    folders.sort_by_key(|d| d["path"].as_str());
    let mut choices = 0;
    for folder in folders {
        let root = folder["path"].as_str().unwrap();
        let scope: std::sync::Arc<str> = root.strip_suffix(&suffix).unwrap().into();
        let device = root.strip_suffix("profiles/").unwrap();
        let active = active_ids(docs, device);
        choices += active.len();
        let Some(ids) = folder["common"]["itemsMap"].as_object() else {
            warnings.push(format!("Skipped {pid:04X} · missing profile index"));
            continue;
        };
        // Device-wide calibration, power and sound settings live in main.json
        // beside profiles/. Per-profile values always take precedence.
        let path = format!("{device}main.json");
        let shared = docs
            .iter()
            .find(|d| d["path"] == path)
            .and_then(|node| body(node).ok())
            .filter(|d| d["productId"].is_null() || d["productId"] == pid);
        for (id, live) in ids {
            if live != true {
                continue;
            }
            match decode(docs, root, id) {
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
                Err(e) => warnings.push(format!("Skipped {pid:04X} profile · {e:#}")),
            }
        }
    }
    if choices > 1 || choices == 1 && !records.iter().any(|r| r.active) {
        for record in &mut records {
            record.active = false;
        }
        warnings.push(format!(
            "{pid:04X} · Active profile unclear. Check the selection after import."
        ));
    }
    records
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{convert, doc, example};
    use super::*;
    use serde_json::json;

    const CATALOG: u16 = 0xa7;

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

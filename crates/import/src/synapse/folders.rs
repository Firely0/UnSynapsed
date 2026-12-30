//! Match editor records by GUID before using the final, conflict-resolved
//! library name. A label in an old folder record must never rewire a macro.
use super::*;
use crate::model::folders::Folder;
use std::collections::BTreeSet;
#[derive(Default)]
struct Entries {
    placed: BTreeMap<String, Option<Folder>>,
    dates: BTreeMap<String, u64>,
    folders: BTreeMap<Folder, u64>,
}

// editorProfiles uses milliseconds since 1970. Never infer a date from
// a GUID, a file name or the modification time of the database.
fn created(node: &Value) -> Option<u64> {
    let d = &node["date"];
    d.as_u64()
        .or_else(|| d.as_str()?.parse().ok())
        .or_else(|| d.as_f64().filter(|n| n.fract() == 0.).map(|n| n as u64))
        .filter(|v| (1..=253_402_300_799_999).contains(v))
}
fn walk(node: &Value, at: &mut Folder, by_guid: &BTreeMap<String, String>, out: &mut Entries) {
    if let Some(entries) = node.as_array().or_else(|| node["profiles"].as_array()) {
        for entry in entries {
            walk(entry, at, by_guid, out);
        }
    } else if node["type"] == "folder" {
        if at.len() >= 16 {
            return;
        }
        if let (Some(name), Some(children)) = (node["name"].as_str(), node["childs"].as_array()) {
            // An invalid path still conflicts with another placement of
            // the same GUID. Keep a rejected component instead of copying
            // an oversized label into every descendant's path.
            at.push(if name.len() <= 99 {
                name.into()
            } else {
                String::new()
            });
            if out.folders.len() < 1024
                && !at.iter().any(String::is_empty)
                && let Some(date) = created(node)
            {
                out.folders.entry(at.clone()).or_insert(date);
            }
            for item in children {
                walk(item, at, by_guid, out);
            }
            at.pop();
        }
    } else if let Some(id) = node["guid"].as_str().or_else(|| node.as_str())
        && let Some(name) = by_guid.get(id)
    {
        if let Some(date) = created(node) {
            out.dates
                .entry(name.clone())
                .and_modify(|old| *old = (*old).min(date))
                .or_insert(date);
        }
        if at.is_empty() {
            return;
        }
        out.placed
            .entry(name.clone())
            .and_modify(|p| {
                if p.as_ref() != Some(at) {
                    *p = None;
                }
            })
            .or_insert_with(|| Some(at.clone()));
    }
}
fn payload(text: &str, budget: &mut json::Budget) -> Result<Value> {
    #[derive(serde::Deserialize)]
    struct Envelope<'a> {
        #[serde(borrow)]
        payload: &'a serde_json::value::RawValue,
    }
    let raw = serde_json::from_str::<Envelope<'_>>(text)?.payload.get();
    // Depending on the store revision the folder tree is either a
    // direct JSON value or JSON encoded in a string.
    let inner: String;
    let data = if raw.starts_with('"') {
        inner = serde_json::from_str(raw)?;
        inner.as_str()
    } else {
        raw
    };
    budget.check(data.as_bytes())?;
    Ok(serde_json::from_str(data)?)
}

pub(super) fn collect(rows: &[Value], names: &BTreeMap<String, String>) -> Result<Folders> {
    let mut found = Entries::default();
    let mut budget = json::Budget::default();
    for row in rows {
        if !row["path"]
            .as_str()
            .is_some_and(|s| s.contains("/macro/editorProfiles"))
        {
            continue;
        }
        let Some(text) = row["common"]["body"].as_str() else {
            continue;
        };
        match payload(text, &mut budget) {
            Ok(data) => walk(&data, &mut vec![], names, &mut found),
            Err(e) if e.is::<json::TooLarge>() => return Err(e),
            Err(_) => continue,
        }
    }
    let mut folders = Folders {
        created: found.dates,
        ..Default::default()
    };
    for (name, path) in found.placed {
        if let Some(p) = path {
            folders.attach(&name, &p);
        }
    }
    folders.folder_dates = found
        .folders
        .into_iter()
        .filter(|(p, _)| folders.paths.contains(p))
        .collect();
    Ok(folders)
}
pub(super) fn from_records(rows: &[Value], macros: &[Value]) -> Result<Folders> {
    let mut seen = BTreeSet::new();
    let mut unique = BTreeMap::new();
    for m in macros {
        let Some(id) = m["guid"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        if !seen.insert(id) {
            unique.remove(id);
        } else if let Some(name) = m["name"].as_str().filter(|s| s.len() <= 99) {
            unique.insert(id.into(), name.into());
        }
    }
    collect(rows, &unique)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn row(child: Value) -> Value {
        let payload = json!({"type":"folder","name":"Games","childs":[{"type":"folder","name":"Keys","childs":[child]}]});
        json!({"path":"/macro/editorProfiles/group","common":{"body":json!({"payload":payload.to_string()}).to_string()}})
    }

    #[test]
    fn folder_payloads_share_one_budget_but_failed_metadata_leaves_the_actions_usable() -> Result<()>
    {
        use crate::synapse::{
            json::{Budget, TooLarge},
            profiles::fixtures,
            store::LIMIT,
        };
        let mut remaining = Budget::default();
        remaining.charge(LIMIT - 67)?;
        assert_eq!(payload(r#"{"payload":[]}"#, &mut remaining)?, json!([]));
        assert!(
            payload(r#"{"payload":"[]"}"#, &mut remaining)
                .unwrap_err()
                .is::<TooLarge>()
        );

        let (docs, macros) = fixtures::mouse_records();
        let deep = format!("{}0{}", "[".repeat(64), "]".repeat(64));
        let folders = vec![json!({"path":"/macro/editorProfiles/test",
            "common":{"body":json!({"payload":deep}).to_string()}})];
        let mut selection = fixtures::installed(docs, macros, folders);
        let (lib, notes) = selection.preview(
            None,
            &Library::default(),
            None,
            true,
            true,
            &Default::default(),
        )?;
        assert_eq!(lib.macros.len(), 1);
        assert_eq!(lib.profiles[0].macro_names[&65], lib.macros[0].name);
        assert!(lib.folders.is_empty());
        assert!(notes.contains("Could not load macro folders"), "{notes}");
        Ok(())
    }

    #[test]
    fn invalid_folder_names_cannot_expand_into_paths_or_make_a_duplicate_placement_unique()
    -> Result<()> {
        let oversized = json!({"type":"folder", "name":"x".repeat(100), "date":4, "childs":[
            {"guid":"x","date":8},{"guid":"y"}
        ]});
        let docs = [row(oversized), row(json!("x")), row(json!("z"))];
        let records = [
            json!({"guid":"x", "name":"Ambiguous"}),
            json!({"guid":"y", "name":"Invalid"}),
            json!({"guid":"z", "name":"Valid"}),
        ];
        let folders = from_records(&docs, &records)?;
        assert_eq!(folders.created["Ambiguous"], 8);
        assert_eq!(folders.entries.len(), 1);
        assert_eq!(folders.entries["Valid"], ["Games", "Keys"]);

        let mut found = Entries::default();
        for i in 0..1025 {
            let entry = json!({"type":"folder","name":i.to_string(),"date":1,"childs":[]});
            walk(&entry, &mut Vec::new(), &BTreeMap::new(), &mut found);
        }
        assert_eq!(found.folders.len(), 1024);
        Ok(())
    }

    #[test]
    fn import_preserves_creation_order_across_renames_at_root_and_in_folders() {
        let docs = [
            row(json!({"type":"file","guid":"x","date":500})),
            json!({"path":"/macro/editorProfiles/group","common":{"body":json!({"payload":[{"type":"file","guid":"y","date":1234.0}]}).to_string()}}),
        ];
        let entries = [
            json!({"guid":"x","name":"One"}),
            json!({"guid":"y","name":"Two"}),
        ];
        let f = from_records(&docs, &entries).unwrap();
        assert_eq!(f.created["One"], 500);
        assert_eq!(f.created["Two"], 1234);
        let mut target = Folders::default();
        let new = [Sequence {
            name: "One (2)".into(),
            ..Default::default()
        }];
        target.import(&f, &new, Some(&BTreeMap::from([("One", "One (2)".into())])));
        assert_eq!(
            target.created,
            BTreeMap::from([("One (2)".to_owned(), 500)])
        );
        target.validate(&new).unwrap();
    }
    #[test]
    fn only_a_unique_guid_can_place_the_new_macro() {
        let r = row(json!({"type":"file","guid":"x","name":"wrong"}));
        let docs = [r.clone(), row(json!("missing"))];
        let original = json!({"guid":"x","name":"Jump"});
        let f = from_records(&docs, std::slice::from_ref(&original)).unwrap();
        assert_eq!(f.entries["Jump"], ["Games", "Keys"]);
        for duplicate in [original.clone(), json!({"guid":"x"})] {
            assert!(
                from_records(std::slice::from_ref(&r), &[original.clone(), duplicate])
                    .unwrap()
                    .is_empty()
            );
        }
        let mut target = Folders::default();
        target.import(
            &f,
            &[Sequence {
                name: "Jump (2)".into(),
                ..Default::default()
            }],
            Some(&BTreeMap::from([("Jump", "Jump (2)".into())])),
        );
        assert!(!target.entries.contains_key("Jump"));
        assert_eq!(target.entries["Jump (2)"], ["Games", "Keys"]);
    }
}

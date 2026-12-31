//! Stage host-only profile switches until every selected record has a
//! collision-free local name. An account path is never persisted and
//! neither a profile name nor a serial number is a lookup key.
use super::*;
use std::sync::Arc;
use switches::{Button, Hint, Local, Reference, identifier};
#[cfg(test)]
mod tests;

type Address = (Arc<str>, u16, String);

fn id(data: &Value) -> Option<String> {
    data["guid"]
        .as_str()
        .filter(|s| identifier(s))
        .map(str::to_owned)
}

pub(super) fn reference(model: u16, row: &Value) -> Option<Reference> {
    let (model, group) = match row["outputType"].as_str()? {
        "profileNavigationGroup" => {
            let group = &row["profileNavigationGroup"];
            // Never convert a numbered hardware assignment to a host action.
            if !group["profileId"].is_null() {
                return None;
            }
            (model, group)
        }
        "interDeviceGroup" => {
            let inter = &row["interDeviceGroup"];
            if inter["interDeviceType"] != "profileNavigationGroup" {
                return None;
            }
            let pid = &inter["interPID"];
            let pid = pid
                .as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .or_else(|| pid.as_str()?.parse::<u16>().ok())?;
            if pid == 0 {
                return None;
            }
            // A matching GUID in a different editor cannot supply this
            // target. Keep unknown PIDs available for manual review only.
            let model = crate::profile_file::editor_pid(pid).unwrap_or(pid);
            (model, &inter["profileNavigationGroup"])
        }
        _ => return None,
    };
    if group["profileNavigationAssignment"] != "Specific" {
        return None;
    }
    let lighting = match group.get("lightpacId") {
        None | Some(Value::Null) => None,
        Some(v) if v == "" => None,
        Some(v) => Some(v.as_str().filter(|s| identifier(s))?.to_owned()),
    };
    Some(Reference {
        model,
        id: id(group)?,
        lighting,
    })
}

#[derive(Default, PartialEq, Eq)]
pub(super) struct Draft {
    source: Option<String>,
    pub buttons: BTreeMap<Button, Reference>,
}

impl Draft {
    pub fn new(data: &Value) -> Self {
        Self {
            source: id(data),
            buttons: BTreeMap::new(),
        }
    }

    pub fn has(&self, key: &str, layer: usize) -> bool {
        !self.buttons.is_empty() && self.buttons.contains_key(&Self::catalog(key, layer))
    }

    pub fn catalog(key: &str, layer: usize) -> Button {
        Button::Catalog {
            input: key.into(),
            shift: layer == 1,
        }
    }
}

#[derive(Default)]
pub(super) struct Index {
    targets: BTreeMap<Address, Option<Local>>,
    ambiguous: std::collections::BTreeSet<Address>,
    known: BTreeMap<Local, Draft>,
    claimed: std::collections::BTreeSet<Local>,
    pending: Vec<(Local, Arc<str>)>,
}

impl Index {
    pub fn new(lib: &Library) -> Self {
        let mut result = Self::default();
        for hint in &lib.pending_switches {
            let draft = result
                .known
                .entry(hint.source.clone())
                .or_insert_with(|| Draft {
                    source: hint.source_id.clone(),
                    ..Default::default()
                });
            draft
                .buttons
                .insert(hint.button.clone(), hint.target.clone());
        }
        result
    }

    // Count before filtering. Excluding one of two ambiguous rows cannot
    // turn the other into a verified target.
    pub fn register(&mut self, model: u16, records: &[records::Record]) {
        for record in records {
            if let Some(id) = id(&record.data) {
                let key = (record.scope.clone(), model, id);
                if self.targets.insert(key.clone(), None).is_some() {
                    self.ambiguous.insert(key);
                }
            }
        }
    }

    /// Single-account XML migration uses an empty scope and keeps game
    /// references outside the library until workspace names are final.
    pub fn staged(&self, model: u16, id: &str) -> Option<Local> {
        let key = (Arc::from(""), model, id.to_owned());
        if self.ambiguous.contains(&key) {
            return None;
        }
        self.targets.get(&key)?.clone()
    }

    /// An otherwise empty button table is not equivalent to a profile
    /// containing only unresolved references. Keep existing edits intact.
    pub fn compatible(&self, model: u16, name: &str, draft: &Draft) -> bool {
        if self.known.is_empty() {
            return draft.buttons.is_empty();
        }
        let local = Local {
            model,
            name: name.into(),
        };
        !self.claimed.contains(&local)
            && self
                .known
                .get(&local)
                .map_or(draft.buttons.is_empty(), |prev| prev == draft)
    }

    pub fn accept(
        &mut self,
        record: &records::Record,
        model: u16,
        name: &str,
        primary: bool,
        draft: Draft,
    ) {
        let source = Local {
            model,
            name: name.into(),
        };
        if primary && let Some(id) = &draft.source {
            let key = (record.scope.clone(), model, id.clone());
            let target = self.targets.entry(key.clone()).or_default();
            if target.replace(source.clone()).is_some() {
                self.ambiguous.insert(key);
            }
        }
        if !draft.buttons.is_empty() {
            // Distinct accounts can have byte-identical sources but point
            // to different targets. Each needs its own reviewable button.
            self.claimed.insert(source.clone());
            if !self.known.contains_key(&source) {
                self.pending.push((source.clone(), record.scope.clone()));
                self.known.insert(source, draft);
            }
        }
    }

    pub fn finish(self, lib: &mut Library, warnings: &mut Vec<String>) -> Result<()> {
        let mut known = self.known;
        for (source, scope) in self.pending {
            let draft = known
                .remove(&source)
                .context("Invalid imported profile references")?;
            ensure!(
                draft.buttons.len() <= switches::LIMIT.saturating_sub(lib.pending_switches.len()),
                "Too many imported profile switches"
            );
            let mut missing = false;
            for (button, target) in draft.buttons {
                let key = (scope.clone(), target.model, target.id.clone());
                let suggestion = if self.ambiguous.contains(&key) {
                    None
                } else {
                    self.targets.get(&key).cloned().flatten()
                };
                missing |= suggestion.is_none();
                lib.pending_switches.push(Hint {
                    source: source.clone(),
                    source_id: draft.source.clone(),
                    button,
                    target,
                    suggestion,
                });
            }
            let status = if missing {
                "Missing or ambiguous profile switch target. Choose a local profile in Customize."
            } else {
                "Review the imported profile switch in Customize."
            };
            warnings.push(format!("{:04X} · {} · {status}", source.model, source.name));
        }
        switches::validate(&lib.pending_switches)
    }
}

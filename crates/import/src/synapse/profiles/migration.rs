//! Read one explicitly selected Synapse 2 or 3 profile source.
//! Conversion is local and produces editor drafts only.
use super::*;
use crate::synapse::{self, xml};
use crate::{bindings::Sequence, catalog::PRODUCTS, model::folders::Folders, profile_file::backup};
use serde_json::json;
use std::collections::BTreeSet;
use unsynapsed_engine::studio::exchange;
mod doc;
mod features;
mod games;
mod intake;
mod macros;
mod mappings;
mod source;
mod stage;
mod synapse2;
#[cfg(test)]
mod tests;

/// Everything after source selection uses this in-memory snapshot. No
/// account name, serial number or old executable path is needed.
#[derive(Default)]
pub struct Source {
    pub archive: bool,
    pub synapse2: bool,
    pub profiles: Vec<DeviceProfile>,
    pub macros: Vec<Macro>,
    pub scenes: Vec<exchange::Entry>,
    pub games: Vec<Title>,
    pub skipped: usize,
    pub warnings: Vec<String>,
    folders: Folders,
}

pub struct DeviceProfile {
    pub pid: u16,
    pub name: String,
    pub supported: bool,
    pub selected: bool,
    pub features: Vec<String>,
    pub omitted: Vec<String>,
    pub skipped: usize,
    // Feature files use the exact source PID. References use the editor
    // that owns its profiles, shared among aliases but distinct on BLE.
    editor: u16,
    id: String,
    data: Value,
}

pub struct Macro {
    pub selected: bool,
    pub sequence: Sequence,
    guid: Option<String>,
}

/// Indices identify rows from this source only. Missing or ambiguous
/// references stay unresolved even if the user later unchecks a row.
pub struct Title {
    pub filename: Option<String>,
    pub profiles: Vec<usize>,
    pub scenes: Vec<usize>,
    pub skipped: usize,
}

/// Suggested local names after resolving *both* source and workspace
/// collisions. These are still inert, pending a separate executable choice.
pub struct Suggestion {
    pub filename: Option<String>,
    pub profiles: Vec<switches::Local>,
    pub scenes: Vec<String>,
    pub skipped: usize,
}

pub struct Staged {
    pub merged: backup::Merged,
    pub fields: FieldReview,
    pub games: Vec<Suggestion>,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
struct Capacity;
impl std::fmt::Display for Capacity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The Synapse source is too large. Choose a smaller backup.")
    }
}
impl std::error::Error for Capacity {}
const LIMIT: Capacity = Capacity;

fn checkpoint(cancel: &impl Fn() -> bool) -> Result<()> {
    ensure!(!cancel(), "Import cancelled");
    Ok(())
}

fn unique(names: &mut BTreeSet<String>, base: &str, limit: usize) -> Result<String> {
    if names.insert(base.into()) {
        return Ok(base.into());
    }
    for i in 2..=synapse::sources::MAX_FILES + 1 {
        let suffix = format!(" ({i})");
        let mut n = base.len().min(limit - suffix.len());
        while !base.is_char_boundary(n) {
            n -= 1;
        }
        let name = format!("{}{suffix}", &base[..n]);
        if names.insert(name.clone()) {
            return Ok(name);
        }
    }
    bail!(LIMIT)
}

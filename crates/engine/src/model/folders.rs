//! Folder paths are display components, never file system paths. Macro names
//! remain stable, globally unique library keys for references and assignments.
use crate::bindings::Sequence;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub type Folder = Vec<String>;
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Folders {
    pub paths: BTreeSet<Folder>,
    pub entries: BTreeMap<String, Folder>,
    // Creation, not last edit. Older libraries retain their original order.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub created: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folder_dates: Vec<(Folder, u64)>,
    // Per-macro editor metadata. Recording preferences do not form part of
    // a macro's playback identity or change the bytes stored on a device.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub delay_modes: BTreeMap<String, u8>,
}

impl Folders {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
            && self.entries.is_empty()
            && self.created.is_empty()
            && self.folder_dates.is_empty()
            && self.delay_modes.is_empty()
    }
    pub fn validate(&self, macros: &[Sequence]) -> Result<()> {
        ensure!(self.paths.len() <= 1024, "Use at most 1,024 macro folders.");
        for p in &self.paths {
            ensure!(
                (1..=16).contains(&p.len()) && self.exists(&p[..p.len() - 1]),
                "Invalid macro folder hierarchy."
            );
            Self::check(p.last().unwrap())?;
        }
        if self.entries.is_empty()
            && self.created.is_empty()
            && self.folder_dates.is_empty()
            && self.delay_modes.is_empty()
        {
            return Ok(());
        }
        let names = macros.iter().map(|m| &m.name).collect::<BTreeSet<_>>();
        ensure!(
            self.delay_modes
                .iter()
                .all(|(name, mode)| names.contains(name) && (1..=3).contains(mode)),
            "Invalid macro recording delay mode."
        );
        let mut seen = BTreeSet::new();
        ensure!(
            self.created.keys().all(|n| names.contains(n))
                && self
                    .folder_dates
                    .iter()
                    .all(|(p, _)| self.paths.contains(p) && seen.insert(p)),
            "Invalid macro creation order."
        );
        ensure!(
            self.entries
                .iter()
                .all(|(k, p)| names.contains(k) && self.paths.contains(p)),
            "Invalid macro folder assignment."
        );
        Ok(())
    }
    pub fn delay_mode(&self, name: &str) -> u8 {
        self.delay_modes.get(name).copied().unwrap_or(0)
    }
    pub fn set_delay_mode(&mut self, name: &str, mode: u8) {
        if (1..=3).contains(&mode) {
            self.delay_modes.insert(name.to_owned(), mode);
        } else {
            self.delay_modes.remove(name);
        }
    }
    pub fn record_new(&mut self, before: &super::Library, macros: &[Sequence]) {
        let new_files = macros.len() > before.macros.len();
        let new_folders = self.paths.len() > before.folders.paths.len();
        if !new_files && !new_folders {
            return;
        }
        let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) else {
            return;
        };
        let date = now.as_millis() as u64;
        if new_files {
            let existing = before
                .macros
                .iter()
                .map(|m| &m.name)
                .collect::<BTreeSet<_>>();
            for m in macros {
                if !existing.contains(&m.name) {
                    self.created.entry(m.name.clone()).or_insert(date);
                }
            }
        }
        if new_folders {
            let known = self
                .folder_dates
                .iter()
                .map(|(p, _)| p.clone())
                .collect::<BTreeSet<_>>();
            for p in self.paths.difference(&before.folders.paths) {
                if !known.contains(p) {
                    self.folder_dates.push((p.clone(), date));
                }
            }
        }
    }
    fn exists(&self, path: &[String]) -> bool {
        path.is_empty() || self.paths.contains(path)
    }
    fn check(name: &str) -> Result<()> {
        ensure!(
            !name.is_empty()
                && name.trim() == name
                && name.len() <= 99
                && !name.chars().any(char::is_control),
            "Enter a folder name of 1–99 bytes."
        );
        Ok(())
    }
    pub fn add(&mut self, parent: &[String], name: &str) -> Result<Folder> {
        Self::check(name)?;
        ensure!(
            self.exists(parent) && parent.len() < 16 && self.paths.len() < 1024,
            "Choose an existing folder within the nesting limit."
        );
        let mut dest = parent.to_vec();
        dest.push(name.into());
        ensure!(
            self.paths.insert(dest.clone()),
            "That folder already exists."
        );
        Ok(dest)
    }
    pub fn place(&mut self, name: &str, dest: &[String]) -> Result<()> {
        ensure!(
            self.exists(dest),
            "The destination folder no longer exists."
        );
        if dest.is_empty() {
            self.entries.remove(name);
        } else {
            self.entries.insert(name.into(), dest.to_vec());
        }
        Ok(())
    }
    // Moving a folder is a single transaction. Deleting just the folder
    // promotes its contents one level without deleting a single macro.
    pub fn relocate(
        &mut self,
        source: &[String],
        parent: &[String],
        name: Option<&str>,
    ) -> Result<()> {
        ensure!(
            self.paths.contains(source) && self.exists(parent),
            "That folder no longer exists."
        );
        ensure!(
            !parent.starts_with(source),
            "A folder cannot contain itself."
        );
        let mut to = parent.to_vec();
        if let Some(n) = name {
            Self::check(n)?;
            to.push(n.into());
        }
        let rewrite = |p: &[String]| {
            if let Some(tail) = p.strip_prefix(source) {
                to.iter().chain(tail).cloned().collect::<Vec<_>>()
            } else {
                p.to_vec()
            }
        };
        let mut paths = BTreeSet::new();
        for p in &self.paths {
            if p == source && name.is_none() {
                continue;
            }
            let dest = rewrite(p);
            ensure!(dest.len() <= 16, "Use at most 16 levels of folders.");
            ensure!(
                paths.insert(dest),
                "That destination already contains a folder with this name."
            );
        }
        self.folder_dates.retain_mut(|(p, _)| {
            if p == source && name.is_none() {
                return false;
            }
            *p = rewrite(p);
            true
        });
        self.paths = paths;
        self.entries.retain(|_, p| {
            *p = rewrite(p);
            !p.is_empty()
        });
        Ok(())
    }
    pub fn contents(&self, path: &[String]) -> BTreeSet<&str> {
        self.entries
            .iter()
            .filter(|(_, p)| p.starts_with(path))
            .map(|(n, _)| n.as_str())
            .collect()
    }
    pub fn delete_tree(&mut self, path: &[String]) -> Result<()> {
        ensure!(
            !path.is_empty() && self.paths.contains(path),
            "Choose an existing folder."
        );
        self.paths.retain(|p| !p.starts_with(path));
        self.folder_dates.retain(|(p, _)| !p.starts_with(path));
        self.entries.retain(|name, p| {
            let remove = p.starts_with(path);
            if remove {
                self.created.remove(name);
                self.delay_modes.remove(name);
            }
            !remove
        });
        Ok(())
    }
    pub fn subset(&self, items: &[Sequence]) -> Self {
        let mut out = Self::default();
        for m in items {
            out.set_delay_mode(&m.name, self.delay_mode(&m.name));
            if let Some(&date) = self.created.get(&m.name) {
                out.created.insert(m.name.clone(), date);
            }
            if let Some(p) = self.entries.get(&m.name) {
                out.attach(&m.name, p);
            }
        }
        let mut seen = BTreeSet::new();
        out.folder_dates.extend(
            self.folder_dates
                .iter()
                .filter(|(p, _)| out.paths.contains(p) && seen.insert(p))
                .cloned(),
        );
        out
    }
    fn include_path(&mut self, p: &[String]) -> bool {
        if p.is_empty() || p.len() > 16 || p.iter().any(|n| Self::check(n).is_err()) {
            return false;
        }
        let missing = (1..=p.len())
            .filter(|&i| !self.paths.contains(&p[..i]))
            .count();
        if self.paths.len() + missing > 1024 {
            return false;
        }
        self.paths.extend((1..=p.len()).map(|i| p[..i].to_vec()));
        true
    }
    pub fn attach(&mut self, name: &str, p: &[String]) {
        // An existing assignment wins. Do not create an unused branch
        // (or consume folder capacity) for a path that will be ignored.
        if self.entries.contains_key(name) || !self.include_path(p) {
            return;
        }
        self.entries
            .entry(name.into())
            .or_insert_with(|| p.to_vec());
    }
    /// Preserve the user's local organization when a source is reimported.
    pub fn import(&mut self, src: &Self, new: &[Sequence], names: Option<&BTreeMap<&str, String>>) {
        let included = new.iter().map(|m| m.name.as_str()).collect::<BTreeSet<_>>();
        let existed = self.paths.clone();
        for (name, &mode) in &src.delay_modes {
            let local = names.and_then(|map| map.get(name.as_str())).unwrap_or(name);
            if included.contains(local.as_str()) {
                self.delay_modes.entry(local.clone()).or_insert(mode);
            }
        }
        for (name, &date) in &src.created {
            let local = names.and_then(|map| map.get(name.as_str())).unwrap_or(name);
            if included.contains(local.as_str()) {
                self.created.entry(local.clone()).or_insert(date);
            }
        }
        for (name, path) in &src.entries {
            let local = names.and_then(|map| map.get(name.as_str())).unwrap_or(name);
            if included.contains(local.as_str()) {
                self.attach(local, path);
            }
        }
        if !new.is_empty() && !src.paths.is_empty() {
            // Attach already created the parents of new macros. Preserve
            // deliberately empty branches, but don't recreate a reused
            // macro's old folder after the user has moved it locally.
            let occupied: BTreeSet<_> = src
                .entries
                .values()
                .map(Vec::as_slice)
                .chain(
                    src.paths
                        .iter()
                        .filter_map(|p| p.split_last().map(|(_, parent)| parent)),
                )
                .collect();
            for p in &src.paths {
                if !occupied.contains(p.as_slice()) {
                    self.include_path(p);
                }
            }
        }
        self.folder_dates.extend(
            src.folder_dates
                .iter()
                .filter(|(p, _)| !existed.contains(p) && self.paths.contains(p))
                .cloned(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attaching_a_reused_macro_does_not_create_ghost_folders() {
        let mut folders = Folders::default();
        folders.attach("Tap", &["My macros".into()]);
        let before = folders.clone();
        folders.attach("Tap", &["Old import".into(), "Nested".into()]);
        assert_eq!(folders, before);
    }

    #[test]
    fn reused_entries_leave_no_empty_folders_but_backups_keep_empty_branches() -> Result<()> {
        let mut out = Folders::default();
        out.attach("Existing", &["Local".into()]);
        let mut source = Folders::default();
        source.attach("Alias", &["Old".into(), "Discard".into()]);
        source.attach("Added", &["Keep".into()]);
        let root = source.add(&[], "Empty")?;
        let leaf = source.add(&root, "Child")?;
        source.folder_dates = vec![(vec!["Old".into()], 10), (leaf.clone(), 20)];
        let new = Sequence {
            name: "Added".into(),
            ..Default::default()
        };
        out.import(
            &source,
            &[new],
            Some(&BTreeMap::from([("Alias", "Existing".into())])),
        );
        assert_eq!(out.entries["Existing"], ["Local"]);
        assert_eq!(out.entries["Added"], ["Keep"]);
        assert_eq!(
            out.paths,
            BTreeSet::from([
                vec!["Local".into()],
                vec!["Keep".into()],
                root,
                leaf.clone()
            ])
        );
        assert_eq!(out.folder_dates, [(leaf, 20)]);
        Ok(())
    }
    #[test]
    fn nested_rename_move_and_unfolder_preserve_the_items() -> Result<()> {
        let mut f = Folders::default();
        let root = f.add(&[], "Raid")?;
        let child = f.add(&root, "Movement")?;
        f.place("Jump", &child)?;
        assert!(f.relocate(&root, &child, Some("Loop")).is_err());
        f.relocate(&root, &[], Some("Games"))?;
        assert_eq!(f.entries["Jump"], ["Games", "Movement"]);
        let path = vec!["Games".into()];
        f.add(&[], "Movement")?;
        let before = f.clone();
        assert!(f.relocate(&path, &[], None).is_err());
        assert_eq!(f, before);
        f.relocate(&["Movement".into()], &[], Some("Other"))?;
        f.relocate(&path, &[], None)?;
        assert_eq!(f.entries["Jump"], ["Movement"]);
        f.relocate(&["Movement".into()], &[], None)?;
        assert!(f.entries.is_empty());
        assert_eq!(f.paths.len(), 1);
        Ok(())
    }
}

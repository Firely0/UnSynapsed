//! Recognize only the documented account and device export layouts. Never
//! extract a ZIP entry or use IDs from XML to choose a filesystem path.
use super::LIMIT;
use crate::{
    model::switches::identifier,
    synapse::{sources::MAX_FILES, vendors},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::Path,
};

const ITEM: usize = 4 * 1024 * 1024;
const TOTAL: usize = 64 * 1024 * 1024;
const INVALID: &str = "Choose a Synapse 2 or 3 profile file or folder.";
const UNSAFE: &str = "The Synapse source contains unsafe or repeated file names.";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Device(Option<u16>),
    Profile(Option<u16>),
    LegacyProfile,
    Feature(Option<u16>, String),
    Macro,
    Lighting,
    Link,
}

fn device<'a>(path: &'a [&'a str]) -> Option<(Option<u16>, &'a [&'a str])> {
    match path {
        ["devices", pid, tail @ ..] if pid.bytes().all(|b| b.is_ascii_digit()) => {
            Some((Some(pid.parse::<u16>().ok().filter(|p| *p != 0)?), tail))
        }
        ["devices", ..] => None,
        _ => Some((None, path)),
    }
}

fn category(name: &str) -> Option<Kind> {
    let lower = name.to_ascii_lowercase();
    if !lower.ends_with(".xml") {
        return None;
    }
    let parts = lower.split('/').collect::<Vec<_>>();
    // Synapse 2 uses a display name for the device folder. Take the
    // identity only from the profile. A folder name can never choose a PID.
    if let ["devices", name, "profiles", _] = parts.as_slice()
        && !name.bytes().all(|b| b.is_ascii_digit())
    {
        return Some(Kind::LegacyProfile);
    }
    let (pid, tail) = device(&parts)?;
    match tail {
        [name] if name.starts_with("deviceinfo") => Some(Kind::Device(pid)),
        ["profiles", _] => Some(Kind::Profile(pid)),
        ["features", id, _] | ["features", id, "1", _] if identifier(id) => {
            Some(Kind::Feature(pid, (*id).into()))
        }
        ["macros", _] if pid.is_none() => Some(Kind::Macro),
        [
            "lightingpacks" | "lightingpack" | "lightpacks" | "lightingeffects" | "chromastudio",
            _,
        ] if pid.is_none() => Some(Kind::Lighting),
        [
            "linkedgames" | "linkedlightpackgames" | "gamelist" | "games" | "gamesignatures",
            _,
        ] if pid.is_none() => Some(Kind::Link),
        [
            "linkedgames.xml"
            | "linkedlightpackgames.xml"
            | "gamesignaturelist.xml"
            | "localgamelist.xml"
            | "usergamelist.xml",
        ] if pid.is_none() => Some(Kind::Link),
        _ => None,
    }
}

fn descend(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower == "devices" {
        return true;
    }
    let parts = lower.split('/').collect::<Vec<_>>();
    if matches!(
        parts.as_slice(),
        ["devices", _] | ["devices", _, "profiles"]
    ) {
        return true;
    }
    let Some((pid, tail)) = device(&parts) else {
        return false;
    };
    match tail {
        [] => pid.is_some(),
        ["profiles" | "features"] => true,
        ["features", id] | ["features", id, "1"] => identifier(id),
        [
            "macros"
            | "lightingpacks"
            | "lightingpack"
            | "lightpacks"
            | "lightingeffects"
            | "chromastudio"
            | "linkedgames"
            | "linkedlightpackgames"
            | "gamelist"
            | "games"
            | "gamesignatures",
        ] => pid.is_none(),
        _ => false,
    }
}

#[derive(Default)]
pub(super) struct Files {
    pub archive: bool,
    pub expects_synapse2: bool,
    pub entries: BTreeMap<String, (Kind, Vec<u8>)>,
    pub skipped: usize,
    paths: BTreeSet<String>,
    used: usize,
}

impl Files {
    fn check(&mut self, name: &str) -> Result<()> {
        ensure!(self.paths.len() < MAX_FILES, LIMIT);
        ensure!(
            name.len() <= 1024
                && !name.contains([':', '\\'])
                && !name.chars().any(char::is_control)
                && name
                    .split('/')
                    .all(|s| !s.is_empty() && !s.ends_with([' ', '.']))
                && self.paths.insert(name.to_lowercase()),
            UNSAFE
        );
        Ok(())
    }

    fn add(&mut self, name: String, kind: Kind, size: u64, source: impl Read) -> Result<()> {
        ensure!(
            size <= ITEM as u64 && self.used + size as usize <= TOTAL,
            LIMIT
        );
        let mut bytes = Vec::new();
        source.take(size + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 == size,
            "The Synapse source changed. Read it again."
        );
        self.used += bytes.len();
        self.entries.insert(name, (kind, bytes));
        Ok(())
    }

    fn directory(&mut self, path: &Path, prefix: &str, cancel: &impl Fn() -> bool) -> Result<()> {
        for entry in fs::read_dir(path)? {
            ensure!(!cancel(), "Import cancelled");
            let entry = entry?;
            let file = entry.file_name();
            let file = file.to_str().context(UNSAFE)?;
            let name = format!("{prefix}{file}");
            self.check(&name)?;
            let meta = entry.path().symlink_metadata()?;
            ensure!(!vendors::link(&meta), UNSAFE);
            if meta.is_dir() && descend(&name) {
                self.directory(&entry.path(), &format!("{name}/"), cancel)?;
            } else if meta.is_file()
                && let Some(kind) = category(&name)
            {
                self.add(name, kind, meta.len(), fs::File::open(entry.path())?)?;
            } else {
                self.skipped += 1;
            }
        }
        Ok(())
    }

    fn zip(&mut self, path: &Path, cancel: &impl Fn() -> bool) -> Result<()> {
        let mut zip =
            zip::ZipArchive::new(fs::File::open(path)?).context("Invalid Synapse archive")?;
        ensure!(zip.len() <= MAX_FILES, LIMIT);
        ensure!(
            !zip.has_duplicate_names() && !zip.has_overlapping_files()?,
            UNSAFE
        );
        for i in 0..zip.len() {
            ensure!(!cancel(), "Import cancelled");
            let file = zip.by_index_raw(i)?;
            let name = file.name()?.replace('\\', "/");
            self.check(name.strip_suffix('/').unwrap_or(&name))?;
            ensure!(!file.encrypted() && !file.is_symlink(), UNSAFE);
            if file.is_dir() {
                continue;
            }
            ensure!(file.is_file(), UNSAFE);
            let Some(kind) = category(&name) else {
                self.skipped += 1;
                continue;
            };
            let size = file.size();
            drop(file);
            self.add(name, kind, size, zip.by_index(i)?)?;
        }
        Ok(())
    }

    pub fn read(path: &Path, cancel: &impl Fn() -> bool) -> Result<Self> {
        ensure!(!cancel(), "Import cancelled");
        ensure!(crate::local::existing(path), INVALID);
        let meta = path.symlink_metadata().context(INVALID)?;
        ensure!(!vendors::link(&meta), UNSAFE);
        let mut files = Self::default();
        if meta.is_dir() {
            let child = path.join("Emily3");
            // Inspect the optional child itself. An existence check would
            // follow a link before we have a chance to reject it.
            let root = match child.symlink_metadata() {
                Ok(info) => {
                    ensure!(info.is_dir() && !vendors::link(&info), UNSAFE);
                    child
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => path.to_owned(),
                Err(e) => return Err(e.into()),
            };
            let prefix = if root
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("profiles"))
            {
                "Profiles/"
            } else {
                ""
            };
            files.directory(&root, prefix, cancel)?;
        } else if meta.is_file()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("xml"))
        {
            files.expects_synapse2 = true;
            // A loose profile is never permission to read its siblings.
            files.add(
                "profile.xml".into(),
                Kind::LegacyProfile,
                meta.len(),
                fs::File::open(path)?,
            )?;
        } else {
            ensure!(
                meta.is_file()
                    && path
                        .extension()
                        .is_some_and(|s| s.eq_ignore_ascii_case("synapse3")
                            || s.eq_ignore_ascii_case("razersynapse")),
                INVALID
            );
            ensure!(meta.len() <= TOTAL as u64, LIMIT);
            files.expects_synapse2 = path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("razersynapse"));
            files.archive = true;
            files.zip(path, cancel)?;
        }
        ensure!(!files.entries.is_empty(), INVALID);
        Ok(files)
    }
}

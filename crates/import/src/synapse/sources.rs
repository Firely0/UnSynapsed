//! Macro sources are discovered by path only. No content is read until
//! the user chooses a specific library or file for review.
mod installed;
#[cfg(test)]
mod tests;
use super::vendors;
use anyhow::{Result, ensure};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

pub(super) use installed::{app_cache, app_engine};
pub use installed::{installed, installed_with_warnings};

pub const EXTENSIONS: &[&str] = &[
    "xml",
    "json",
    "razersynapse",
    "synapse3",
    "synapse4",
    "zip",
    "db",
    "sqlite",
    "sqlite3",
    "lgp",
    "cueprofile",
    "cueprofiledata",
    "cuelibrary",
    "act",
    "prf",
    "dat",
    "ini",
];
pub(super) const MAX_FILES: usize = 4096;

#[derive(Clone, Debug)]
pub struct Library {
    pub title: String,
    pub paths: Vec<PathBuf>,
}

pub fn accepts(file: &Path) -> bool {
    extension(file, EXTENSIONS)
}

fn extension(file: &Path, kinds: &[&str]) -> bool {
    file.extension()
        .is_some_and(|ext| kinds.iter().any(|kind| ext.eq_ignore_ascii_case(kind)))
}

pub(super) fn directory(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|info| info.is_dir() && !vendors::link(&info))
}

/// Discovery checks names and file types only. The snapshot reader checks
/// the manifest, logs, linked blobs and requested stores during preview.
pub fn database_folder(path: &Path) -> bool {
    directory(path) && vendors::regular(&path.join("CURRENT"))
}

// Read at most one directory level. Do not walk installation trees or try
// unrelated .json/.db/.dat files in folders containing a macro library.
fn entries(dir: &Path, dirs: bool, accept: impl Fn(&Path) -> bool) -> Result<Vec<PathBuf>> {
    let mut files = vec![];
    for (i, item) in fs::read_dir(dir)?.enumerate() {
        ensure!(
            i < 4 * MAX_FILES,
            "Folder is too large. Choose individual macro files"
        );
        let path = item?.path();
        if accept(&path)
            && (if dirs {
                directory(&path)
            } else {
                vendors::regular(&path)
            })
        {
            ensure!(files.len() < MAX_FILES, "Too many macro files");
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn folder_file(file: &Path) -> bool {
    extension(
        file,
        &[
            "xml",
            "lgp",
            "razersynapse",
            "synapse3",
            "synapse4",
            "cueprofile",
            "cueprofiledata",
            "prf",
            "act",
        ],
    ) || file.file_name().is_some_and(|name| {
        [
            "Macros.json",
            "MacroDB.db",
            "macro_list.dat",
            "settings.db",
            "settings.json",
            "SS.db",
            "database.db",
            "actions.cuelibrary",
            "hardware-actions.cuelibrary",
            "gamepad-actions.cuelibrary",
            "headset-actions.cuelibrary",
        ]
        .iter()
        .any(|s| name.eq_ignore_ascii_case(s))
    })
}

pub(super) fn expand(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    ensure!(paths.len() <= MAX_FILES, "Too many macro files");
    let mut expanded = vec![];
    let mut seen = BTreeSet::new();
    let mut remaining = MAX_FILES;
    for path in paths {
        if !seen.insert(path.clone()) {
            continue;
        }
        if directory(path) && !vendors::regular(&path.join("CURRENT")) {
            let mut files = entries(path, false, folder_file)?;
            ensure!(
                !files.is_empty(),
                "Choose a macro library, an export file or a folder containing macro files"
            );
            if files.iter().any(|p| {
                p.file_name()
                    .is_some_and(|s| s.eq_ignore_ascii_case("settings.db"))
            }) {
                files.retain(|p| {
                    !p.file_name()
                        .is_some_and(|s| s.eq_ignore_ascii_case("settings.json"))
                });
            }
            ensure!(files.len() <= remaining, "Too many macro files");
            remaining -= files.len();
            expanded.extend(files.into_iter().filter(|p| seen.insert(p.clone())));
        } else {
            ensure!(remaining > 0, "Too many macro files");
            remaining -= 1;
            expanded.push(path.clone());
        }
    }
    Ok(expanded)
}

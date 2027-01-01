//! Join the current user's registered app IDs to local package metadata.
//! Commands, extensions, display names and launcher arguments never supply
//! an executable. Conflicting or shared targets require a manual choice.
use super::super::{Identity, Install, MAX_GAMES, Results, clean, folder, ordinary, read, title};
use super::PackageApp;
use roxmltree::{Document, Node, ParsingOptions};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

pub(super) struct Registration {
    pub(super) folder: PathBuf,
    pub(super) family: String,
    pub(super) full_name: String,
    pub(super) publisher: String,
    pub(super) entries: Vec<(String, String)>,
}

pub(super) const MAX_APPS: usize = 128;

fn single<'a>(parent: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    let mut nodes = parent.children().filter(|n| {
        n.is_element()
            && n.tag_name().name() == name
            && n.tag_name().namespace() == parent.tag_name().namespace()
    });
    let node = nodes.next()?;
    nodes.next().is_none().then_some(node)
}

fn relative(value: &str) -> Option<PathBuf> {
    if value.len() > 256 || !value.to_ascii_lowercase().ends_with(".exe") {
        return None;
    }
    let mut file = PathBuf::new();
    for part in value.split(['/', '\\']) {
        if part.is_empty()
            || part != part.trim()
            || part.ends_with('.')
            || part.contains([':', '*', '?', '"', '<', '>', '|', '%', '$'])
            || part.chars().any(char::is_control)
        {
            return None;
        }
        file.push(part);
    }
    Some(file)
}

struct Candidate {
    file: PathBuf,
    review: bool,
}

impl Registration {
    fn declarations(&self, xml: &str, gdk: bool) -> Option<BTreeMap<String, Candidate>> {
        let doc = Document::parse_with_options(
            xml.trim_start_matches('\u{feff}'),
            ParsingOptions {
                allow_dtd: false,
                nodes_limit: 32768,
                ..Default::default()
            },
        )
        .ok()?;
        let root = doc.root_element();
        let (top, list, item, path) = if gdk {
            ("Game", "ExecutableList", "Executable", "Name")
        } else {
            ("Package", "Applications", "Application", "Executable")
        };
        if root.tag_name().name() != top {
            return None;
        }
        let identity = single(root, "Identity")?;
        let mut fields = self.full_name.split('_');
        if identity.attribute("Name")? != fields.next()?
            || identity.attribute("Version")? != fields.next()?
            || identity.attribute("Publisher")? != self.publisher
        {
            return None;
        }
        let list = single(root, list)?;
        let mut map = BTreeMap::new();
        for app in list.children().filter(|n| {
            n.is_element()
                && n.tag_name().name() == item
                && n.tag_name().namespace() == root.tag_name().namespace()
        }) {
            if app.attribute("StartPage").is_some()
                || app.attribute("IsDevOnly").is_some_and(|v| v != "false")
                || (gdk
                    && app
                        .attribute("TargetDeviceFamily")
                        .is_some_and(|v| v != "PC"))
            {
                continue;
            }
            let Some(file) = app.attribute(path).and_then(relative) else {
                continue;
            };
            let Some(id) = app.attribute("Id") else {
                continue;
            };
            let review = app
                .attributes()
                .any(|a| matches!(a.name(), "Parameters" | "Arguments"));
            if map.len() == MAX_APPS
                || map
                    .insert(id.to_owned(), Candidate { file, review })
                    .is_some()
            {
                return None;
            }
        }
        Some(map)
    }

    pub(super) fn collect(self, results: &mut Results) {
        if self.entries.is_empty() || self.entries.len() > MAX_APPS || !folder(&self.folder) {
            return;
        }
        let mut apps = BTreeMap::<String, Candidate>::new();
        let mut claims = BTreeMap::<_, BTreeSet<_>>::new();
        for (manifest, gdk) in [("AppxManifest.xml", false), ("MicrosoftGame.config", true)] {
            let path = self.folder.join(manifest);
            if let Err(error) = path.symlink_metadata() {
                if error.kind() == std::io::ErrorKind::NotFound {
                    continue;
                }
                return;
            }
            let Some(entries) = read(&path).and_then(|xml| self.declarations(&xml, gdk)) else {
                return;
            };
            for (id, candidate) in entries {
                // A conflicting declaration still claims its second path.
                // Other apps pointing there must also require a manual pick.
                claims
                    .entry(candidate.file.as_os_str().to_ascii_lowercase())
                    .or_default()
                    .insert(id.clone());
                if let Some(old) = apps.get_mut(&id) {
                    old.review |= candidate.review || old.file != candidate.file;
                } else {
                    apps.insert(id, candidate);
                }
            }
        }
        for (aumid, label) in &self.entries {
            if results.games.len() >= MAX_GAMES {
                results.truncated = true;
                return;
            }
            if aumid
                .split_once('!')
                .is_none_or(|(family, _)| family != self.family)
                || self.entries.iter().filter(|(id, _)| id == aumid).count() != 1
            {
                continue;
            }
            let package = PackageApp {
                aumid: aumid.clone(),
                full_name: self.full_name.clone(),
            };
            let Some((_, _, id)) = package.parts() else {
                continue;
            };
            let Some(candidate) = apps.get(id) else {
                continue;
            };
            let Some(title) = title(label) else { continue };
            let stem = candidate
                .file
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            if stem.starts_with("unins")
                || stem.contains("uninstall")
                || stem.ends_with("uninst")
                || matches!(
                    stem.as_str(),
                    "setup" | "install" | "installer" | "update" | "updater"
                )
            {
                continue;
            }
            let file = self.folder.join(&candidate.file);
            if !clean(&file)
                || !file.parent().is_some_and(folder)
                || !ordinary(&file)
                || !file.is_file()
            {
                continue;
            }
            let review = candidate.review
                || claims[&candidate.file.as_os_str().to_ascii_lowercase()].len() > 1
                || !self
                    .folder
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case(&package.full_name))
                || super::super::helper(&stem);
            results.games.push(Install {
                title,
                store: "Windows",
                identity: Identity::Windows(package),
                folder: self.folder.clone(),
                executable: (!review).then_some(file),
                cover: None,
                icon: None,
            });
        }
    }
}

#[cfg(test)]
mod tests;

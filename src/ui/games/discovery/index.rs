//! One immutable index per scan, built on the discovery worker. Display
//! identity never substitutes for the saved executable or its input approval.
use super::*;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(in crate::ui::games) struct Listings {
    items: Vec<Install>,
    ids: Vec<String>,
    by_id: BTreeMap<String, usize>,
    by_path: BTreeMap<PathBuf, Vec<usize>>,
    by_name: BTreeMap<String, Vec<usize>>,
    folders: BTreeMap<PathBuf, Folder>,
    packages: BTreeSet<String>,
    pub(in crate::ui::games) truncated: bool,
    pub(in crate::ui::games) windows_unavailable: bool,
}

#[derive(Default)]
struct Folder {
    count: usize,
    only: Option<usize>,
    titles: BTreeMap<String, Option<usize>>,
}

impl From<Results> for Listings {
    fn from(results: Results) -> Self {
        let mut index = Self {
            items: results.games,
            truncated: results.truncated,
            windows_unavailable: results.windows_unavailable,
            packages: results.game_packages,
            ..Default::default()
        };
        for (i, game) in index.items.iter().enumerate() {
            let id = game.discovery_id();
            index.by_id.insert(id.clone(), i);
            index.ids.push(id);
            if let Some(exe) = &game.executable {
                index.by_path.entry(path_key(exe)).or_default().push(i);
                if let Some(name) = exe.file_name().and_then(|n| n.to_str()) {
                    index
                        .by_name
                        .entry(name.to_ascii_lowercase())
                        .or_default()
                        .push(i);
                }
            }
            // A generic application directory can contain unrelated programs.
            if game.store != "Applications" {
                let folder = index.folders.entry(path_key(&game.folder)).or_default();
                folder.count += 1;
                folder.only = (folder.count == 1 && game.executable.is_none()).then_some(i);
                folder
                    .titles
                    .entry(game.title.to_ascii_lowercase())
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some(i));
            }
        }
        index
    }
}

impl std::ops::Deref for Listings {
    type Target = [Install];
    fn deref(&self) -> &[Install] {
        &self.items
    }
}

// Same comparisons as programs::same_path. Preserve case and non-UTF-8
// path components on Unix. No filesystem access during a gallery redraw.
fn path_key(path: &Path) -> PathBuf {
    if cfg!(windows) {
        path.to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase()
            .into()
    } else {
        path.to_owned()
    }
}

impl Listings {
    pub(in crate::ui::games) fn id(&self, index: usize) -> &str {
        &self.ids[index]
    }

    pub(in crate::ui::games) fn get_id(&self, id: &str) -> Option<&Install> {
        self.by_id.get(id).map(|&i| &self[i])
    }

    pub(in crate::ui::games) fn category(&self, index: usize) -> Category {
        let game = &self[index];
        if installed::is_program(game) && !self.packages.contains(self.id(index)) {
            Category::Program
        } else {
            Category::Game
        }
    }

    // Explicit provenance and an exact program always reserve their targets,
    // even for removed rules. Infer older manual links only when unambiguous.
    fn matches(&self, key: &str, rule: &Game, mut visit: impl FnMut(usize)) {
        if let Some(id) = &rule.discovery_id
            && let Some(&index) = self.by_id.get(id)
        {
            visit(index);
        }
        let exact = match &rule.program {
            Some(path) => self.by_path.get(&path_key(path)),
            None => self.by_name.get(&key.to_ascii_lowercase()),
        };
        if let Some(indices) = exact {
            for &index in indices {
                visit(index);
            }
            return;
        }
        let Some(program) = &rule.program else { return };
        if rule.discovery_id.is_some() {
            return;
        }
        let title = rule.title(key).to_ascii_lowercase();
        for parent in program.ancestors().skip(1) {
            if let Some(folder) = self.folders.get(&path_key(parent))
                && let Some(index) = folder
                    .only
                    .or_else(|| folder.titles.get(&title).copied().flatten())
            {
                visit(index);
            }
        }
    }

    pub(super) fn unique_match(&self, key: &str, rule: &Game) -> Option<usize> {
        if let Some(id) = &rule.discovery_id {
            return self.by_id.get(id).copied();
        }
        let mut found = None;
        let mut ambiguous = false;
        self.matches(key, rule, |index| {
            ambiguous |= found.is_some_and(|first| first != index);
            found = Some(index);
        });
        found.filter(|_| !ambiguous)
    }

    pub(in crate::ui::games) fn available(
        &self,
        saved: &crate::games::Games,
        hidden: &HiddenGames,
    ) -> impl Iterator<Item = usize> + use<> {
        let mut reserved = vec![false; self.len()];
        for (key, rule) in saved {
            self.matches(key, rule, |i| reserved[i] = true);
        }
        for id in hidden.keys() {
            if let Some(&i) = self.by_id.get(id) {
                reserved[i] = true;
            }
        }
        reserved
            .into_iter()
            .enumerate()
            .filter_map(|(i, used)| (!used).then_some(i))
    }
}

//! Profile sharing stays separate from hardware, local app permissions
//! and slot ownership. Every file is staged against a library snapshot.
mod portable;
pub use portable::backup;
pub(crate) use portable::keymaps::numbered;
pub use portable::sharing::{Contents, Sharing};
#[cfg(test)]
mod tests;
use crate::{
    bindings::motion::Space,
    catalog::PRODUCTS,
    model::{Library, Model},
    synapse::profiles::package::Package,
};
use anyhow::{Context, Result, ensure};
use portable::Portable;
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const LIMIT: u64 = 32 * 1024 * 1024;
/// Applies to one .unsynapsed file, including any profile dependencies.
pub const MAX_PROFILES: usize = 512;

/// Conversion choices for one source macro and its transitive calls.
/// Keep only the movement modes and wheel conventions in the picker.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MacroHints {
    pub wheel: bool,
    pub assume_screen: bool,
    pub spaces: Vec<Space>,
}

impl MacroHints {
    pub(crate) fn include(&mut self, other: &Self) -> bool {
        let before = (self.wheel, self.assume_screen, self.spaces.len());
        self.wheel |= other.wheel;
        self.assume_screen |= other.assume_screen;
        for &space in &other.spaces {
            if !self.spaces.contains(&space) {
                self.spaces.push(space);
            }
        }
        before != (self.wheel, self.assume_screen, self.spaces.len())
    }
}

pub struct Assignment {
    id: String,
    hints: MacroHints,
    pub name: String,
    pub enabled: bool,
}
pub struct KeymapSwitch {
    pub input: String,
    pub action: crate::bindings::keymaps::Action,
    pub enabled: bool,
}
pub struct Choice {
    pub name: String,
    pub enabled: bool,
    pub assignments: Vec<Assignment>,
    pub missing: BTreeSet<String>,
    pub turn_paths: Vec<PathBuf>,
    pub member: Option<crate::product::keymaps::Member>,
    pub switches: Vec<KeymapSwitch>,
}
impl Choice {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            enabled: true,
            assignments: vec![],
            missing: BTreeSet::new(),
            turn_paths: vec![],
            member: None,
            switches: vec![],
        }
    }
    pub fn add(&mut self, id: &str, name: &str) {
        self.add_with_hints(id, name, MacroHints::default());
    }
    pub(crate) fn add_with_hints(&mut self, id: &str, name: &str, hints: MacroHints) {
        self.assignments.push(Assignment {
            id: id.into(),
            hints,
            name: name.into(),
            enabled: true,
        });
    }
    pub fn omissions(&self) -> BTreeSet<&str> {
        self.missing
            .iter()
            .map(String::as_str)
            .chain(
                self.assignments
                    .iter()
                    .filter(|a| !a.enabled)
                    .map(|a| a.id.as_str()),
            )
            .collect()
    }
    pub fn select(&mut self, value: bool) {
        self.enabled = value;
        if value {
            for row in &mut self.assignments {
                row.enabled = true;
            }
            for row in &mut self.switches {
                row.enabled = true;
            }
        }
    }
}
#[derive(Default)]
pub struct Options {
    pub model: u16,
    pub rows: Vec<Choice>,
    pub warnings: Vec<String>,
    pub wheel: bool,
    pub legacy: bool,
    pub movement: bool,
    pub assume_screen: bool,
    pub spaces: Vec<Space>,
    pub source_origin: [i32; 2],
    pub target_screen: Option<[i32; 2]>,
    pub screen: [i32; 2],
    pub scale: f64,
    pub timing: bool,
    /// Local file exchange only. Inclusion never transfers device approval.
    pub include_turn_paths: bool,
    pub sharing: Sharing,
}
impl Options {
    pub fn selected_macro_hints(&self) -> MacroHints {
        // In the macro-only picker all records in this file are reviewed.
        if self.rows.is_empty() {
            return MacroHints {
                wheel: self.wheel,
                spaces: self.spaces.clone(),
                assume_screen: self.assume_screen,
            };
        }
        let mut selected = MacroHints::default();
        for assignment in self
            .rows
            .iter()
            .filter(|p| p.enabled)
            .flat_map(|p| &p.assignments)
            .filter(|a| a.enabled)
        {
            selected.include(&assignment.hints);
        }
        selected
    }

    pub(crate) fn set_macro_hints(&mut self, hints: MacroHints) {
        self.wheel = hints.wheel;
        self.assume_screen = hints.assume_screen;
        self.movement = !hints.spaces.is_empty();
        self.spaces = hints.spaces;
    }

    pub fn valid_geometry(&self) -> bool {
        let spaces = self.selected_macro_hints().spaces;
        spaces.is_empty()
            || ((0.25..=8.).contains(&self.scale)
                && self
                    .source_origin
                    .iter()
                    .all(|n| (-131072..=131072).contains(n))
                && (spaces == [Space::Start]
                    || self.screen.iter().all(|n| (1..=131072).contains(n))))
    }

    pub fn include_bank(&mut self, bank: &str) {
        for row in &mut self.rows {
            if !row.enabled && row.member.as_ref().is_some_and(|m| m.bank == bank) {
                row.select(true);
            }
        }
    }
}
enum Data {
    Local(Portable),
    Vendor(Package),
}
pub struct File {
    data: Data,
    pub options: Options,
}
pub fn accepts(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("synapse4") || ext.eq_ignore_ascii_case("unsynapsed")
        })
}
/// Receiver aliases use their model's editor. The dedicated Naga and
/// its catalog Bluetooth editor share a model but exchange distinct data.
pub fn editor_pid(pid: u16) -> Option<u16> {
    let p = PRODUCTS.get(&pid)?;
    if p.dedicated() {
        Some(p.model)
    } else {
        crate::catalog::Product::catalog_editor(p.model).map(|editor| editor.pid)
    }
}

impl File {
    pub fn editor(&self) -> u16 {
        match &self.data {
            Data::Vendor(package) => package.editor(),
            Data::Local(data) => data.editor(),
        }
    }
    pub fn open(path: &Path, expected: Option<u16>) -> Result<Self> {
        ensure!(
            accepts(path),
            "Choose a .synapse4 or .unsynapsed profile file"
        );
        ensure!(
            fs::symlink_metadata(path)?.is_file(),
            "Select a regular local file"
        );
        let file = fs::File::open(path)?;
        ensure!(
            file.metadata()?.len() <= LIMIT,
            "Profile files must be 32 MiB or smaller"
        );
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        ensure!((bytes.len() as u64) <= LIMIT, "Profile file is too large");
        let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
        let mut options = Options::default();
        let data = if path.extension().unwrap().eq_ignore_ascii_case("synapse4") {
            Data::Vendor(Package::open(bytes, &mut options)?)
        } else {
            Data::Local(Portable::open(bytes, &mut options)?)
        };
        let file = Self { data, options };
        let editor = file.editor();
        let p = PRODUCTS
            .get(&editor)
            .context("Unknown device in profile file")?;
        if let Some(pid) = expected {
            ensure!(
                editor_pid(pid) == Some(editor),
                "These profiles belong to {}. Import the file in Settings → Profiles instead.",
                format_args!("{} · {:04X}", p.name, p.pid)
            );
        }
        Ok(file)
    }
    pub fn library(lib: &Library, pid: u16) -> Result<Self> {
        let mut options = Options::default();
        let editor = editor_pid(pid).context("Unknown device in profile file")?;
        let data = Portable::library(lib, editor, &mut options)?;
        Ok(Self {
            data: Data::Local(data),
            options,
        })
    }
    pub fn vendor(&self) -> bool {
        matches!(self.data, Data::Vendor(_))
    }
    /// Read-only summary of the current local transfer selection. Vendor
    /// imports use their separate field-by-field conversion preview.
    pub fn contents(&self) -> Option<Result<Contents>> {
        match &self.data {
            Data::Local(bundle) => Some(bundle.contents(&self.options)),
            Data::Vendor(_) => None,
        }
    }
    pub fn check_keymaps(&self) -> Result<()> {
        match &self.data {
            Data::Local(bundle) => bundle.check_links(&self.options),
            Data::Vendor(_) => Ok(()),
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn merge(self, before: &Library, model: &Model) -> Result<(Library, String)> {
        self.merge_selected(before, model, &Default::default())
    }
    pub fn merge_selected(
        &self,
        before: &Library,
        model: &Model,
        choices: &crate::model::reuse::Choices,
    ) -> Result<(Library, String)> {
        self.merge_reviewed(before, model, choices, None)
    }
    pub fn merge_reviewed(
        &self,
        before: &Library,
        model: &Model,
        choices: &crate::model::reuse::Choices,
        mut review: Option<&mut crate::synapse::profiles::FieldReview>,
    ) -> Result<(Library, String)> {
        if let Some(fields) = review.as_deref_mut() {
            *fields = Default::default();
        }
        let options = &self.options;
        let (mut after, details) = match &self.data {
            Data::Local(file) => file.clone().select(options)?.merge(before, choices)?,
            Data::Vendor(package) => package
                .clone()
                .merge_reviewed(options, before, choices, review)?,
        };
        // A file import can't change a previous profile selection or connect
        // a new local profile to a hardware slot.
        after.selected.clone_from(&before.selected);
        after.validate(model)?;
        let mut added = Vec::new();
        for p in &after.profiles {
            if !before.profiles.contains(p) {
                added.push(format!("Profile · {}", p.name));
            }
        }
        if let Some(set) = after.products.get(&options.model) {
            for name in set.entries.keys() {
                if before.products.get(&options.model).is_none_or(|s| {
                    s.entries.get(name) != set.entries.get(name)
                        || s.settings.get(name) != set.settings.get(name)
                        || s.preferences.get(name) != set.preferences.get(name)
                        || s.stage_options.get(name) != set.stage_options.get(name)
                }) {
                    added.push(format!("Profile · {name}"));
                }
            }
        }
        for item in &after.macros[before.macros.len()..] {
            added.push(format!("Macro · {}", item.name));
        }
        if added.is_empty() {
            added.push("No new profiles or macros.".into());
        }
        added.extend(options.warnings.iter().cloned());
        if !details.is_empty() {
            added.push(details);
        }
        Ok((after, added.join("\n")))
    }
    pub fn export(self, dir: &Path) -> Result<PathBuf> {
        let Data::Local(bundle) = self.data else {
            anyhow::bail!("Only library profiles can be exported")
        };
        bundle.select(&self.options)?.write(dir)
    }
}

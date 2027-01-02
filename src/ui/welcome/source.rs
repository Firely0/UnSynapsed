//! File names only suggest the initial review. The import worker checks
//! local storage and handles directories before interpreting a file suffix.
use super::*;
use file_browser::Kind;

pub(super) const SHARE_HINT: &str = "Choose one option for this .synapse4 file. After setup, open it again in Profiles or Macro to review the other.";
pub(super) const NATIVE_HINT: &str =
    "For .unsynapsed files, select only Device profiles. Assigned macros are included.";
pub(super) const MACRO_HINT: &str = "For a macro export, select only Macros. For profiles, open a profile file or a Synapse 4 database folder containing CURRENT.";
pub(super) const BACKUP_HINT: &str = "For .unsynapsed-backup files, finish setup and open Settings → Profiles → Portable backup → Preview restore.";
pub(super) const LEGACY_HINT: &str = "For Synapse 2 or 3 profiles, finish setup and open Settings → Profiles → Migrate Synapse 2 or 3. To import macros here, select only Macros.";

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Unknown,
    Native,
    Share,
    Macros,
    LegacyProfiles,
    Backup,
}

impl Format {
    fn file(path: &Path) -> Self {
        if crate::profile_file::accepts(path) {
            if synapse::sources::accepts(path) {
                Self::Share
            } else {
                Self::Native
            }
        } else if Kind::Backup.accepts(path) {
            Self::Backup
        } else if Kind::LegacyProfiles.accepts(path)
            && !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("xml"))
        {
            Self::LegacyProfiles
        } else if synapse::sources::accepts(path) {
            Self::Macros
        } else {
            Self::Unknown
        }
    }

    fn problem(self, profiles: bool, macros: bool) -> Option<&'static str> {
        match self {
            Self::Share if profiles == macros => Some(SHARE_HINT),
            Self::Native if !profiles || macros => Some(NATIVE_HINT),
            Self::LegacyProfiles if profiles => Some(LEGACY_HINT),
            Self::Macros if profiles => Some(MACRO_HINT),
            Self::Backup => Some(BACKUP_HINT),
            _ => None,
        }
    }
}

pub(super) fn stage(
    path: &Path,
    before: Destination,
    model: &'static Model,
    profiles: bool,
    macros: bool,
    cancel: &AtomicBool,
) -> Result<SetupRead> {
    ensure!(!cancel.load(Ordering::Relaxed), "Import cancelled");
    ensure!(file_browser::local(path), "Choose a file on a local drive");
    ensure!(profiles || macros, "Select profiles, macros or both.");
    if synapse::sources::database_folder(path) {
        return Review::database(before, model, path, None, profiles, macros)
            .map(SetupRead::preview);
    }
    if path.is_dir() {
        ensure!(macros, "{MACRO_HINT}");
    } else {
        let format = Format::file(path);
        if let Some(problem) = format.problem(profiles, macros) {
            anyhow::bail!(problem);
        }
        if profiles && matches!(format, Format::Share | Format::Native) {
            return SetupRead::profiles(path, before, model);
        }
        ensure!(
            format != Format::Unknown && path.is_file(),
            "Choose a profile file, a supported macro file or folder, or a copied Synapse database."
        );
    }
    SetupRead::macros(&[path.to_owned()], before, model, profiles, cancel)
}

impl Welcome {
    fn format(&self) -> Format {
        if !self.manual || self.picked == Some(Kind::Folder) {
            return Format::Unknown;
        }
        Format::file(file_browser::input_path(&self.path))
    }

    pub(super) fn suggest_scope(&mut self, picker: Option<Kind>) {
        self.picked = picker;
        if self.chosen_scope {
            return;
        }
        (self.profiles, self.macros) = match self.format() {
            // A drop or paste doesn't indicate which review to open.
            Format::Share => (picker == Some(Kind::Profiles), picker == Some(Kind::Macros)),
            Format::Native => (true, false),
            Format::Macros | Format::LegacyProfiles => (false, true),
            Format::Unknown | Format::Backup => (true, true),
        };
    }

    pub(super) fn scope(&mut self, ui: &mut Ui) -> bool {
        let format = self.format();
        let exclusive = format == Format::Share;
        let hint = match format {
            Format::Share => Some(SHARE_HINT),
            Format::Native => Some(NATIVE_HINT),
            Format::LegacyProfiles => Some(LEGACY_HINT),
            _ => format.problem(self.profiles, self.macros),
        };
        if let Some(hint) = hint {
            ui.label(tr(hint));
        }
        if format == Format::Backup {
            return false;
        }
        let choose_profile = option(
            ui,
            self.profiles && !(exclusive && self.macros),
            exclusive,
            tr("Device profiles"),
            tr("Settings, button assignments and the macros they use."),
        );
        ui.add_space(6.);
        let choose_macros = option(
            ui,
            self.macros && !(exclusive && self.profiles),
            exclusive,
            tr("Macros"),
            tr("Supported macros, including their names and delays."),
        );
        if choose_profile || choose_macros {
            self.chosen_scope = true;
            self.error = None;
            if exclusive {
                (self.profiles, self.macros) = (choose_profile, choose_macros);
            } else {
                self.profiles ^= choose_profile;
                self.macros ^= choose_macros;
            }
        }
        (self.profiles || self.macros) && format.problem(self.profiles, self.macros).is_none()
    }
}

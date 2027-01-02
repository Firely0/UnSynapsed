//! Coordinated library and desktop saves. Only the local preferences needed
//! to finish a checked edit enter the temporary journal. A backup file never
//! supplies a path, journal or permission to this layer.
use super::*;
use crate::storage::{lock, pending_workspace, persist_checked, read_optional};
use crate::ui::{game_keys, profiles::Group, reconnect};
use anyhow::Context as _;
use std::{fs, path::PathBuf};
mod migration;
mod repair;
pub(super) use migration::Migration;
mod restore;
pub(super) use restore::{Merge, restore_folder};
mod switches;
pub(in crate::ui) use repair::WorkspaceRepair;

#[cfg(test)]
mod tests;

const CHANGED: &str = "The library or desktop settings changed. Reopen UnSynapsed before saving.";
const CONFLICT: &str = "A workspace save was interrupted and the files changed separately. Automatic links are paused.";

type Digest = [u8; 32];
fn digest(bytes: &[u8]) -> Digest {
    let mut result = [0; 32];
    result.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
    result
}

/// Both paths are derived from the active workspace, never from file data.
struct Files {
    library: PathBuf,
    desktop: PathBuf,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u8,
    library_before: Option<Digest>,
    library_after: Digest,
    desktop_before: Option<Digest>,
    desktop_after: Digest,
    settings: Box<Preferences>,
    affected: repair::Affected,
}

struct Contents {
    library: Library,
    desktop: Preferences,
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Original,
    Saved,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Boundary {
    Prepared,
    Library,
    Desktop,
}

#[derive(PartialEq, Eq)]
struct Revision {
    library: Option<Vec<u8>>,
    desktop: Option<Vec<u8>>,
}

impl Files {
    fn for_desktop(desktop: &Path, model: &Model) -> Result<Self> {
        let dir = desktop.parent().context(CHANGED)?;
        Self::new(Library::path_in(dir, model)?, desktop.to_owned())
    }
    fn new(library: PathBuf, desktop: PathBuf) -> Result<Self> {
        ensure!(
            library.parent() == desktop.parent() && library != desktop,
            "{CHANGED}"
        );
        Ok(Self { library, desktop })
    }
    fn locks(&self) -> Result<(fs::File, fs::File)> {
        Ok((lock(&self.library)?, lock(&self.desktop)?))
    }
    fn current(&self) -> Result<Revision> {
        Ok(Revision {
            library: read_optional(&self.library)?,
            desktop: read_optional(&self.desktop)?,
        })
    }

    /// The journal is published before changing the library. The library's
    /// exact bytes decide whether to abandon or finish the desktop change.
    /// Any independent edit leaves all files intact for review.
    fn resolve(&self, bytes: &[u8]) -> Result<Outcome> {
        let pending = pending_workspace(&self.desktop);
        ensure!(
            fs::symlink_metadata(&pending)?.is_file() && fs::read(&pending)? == bytes,
            "{CONFLICT}"
        );
        let entry: Journal = serde_json::from_slice(bytes)?;
        ensure!(entry.version == 1, "{CONFLICT}");
        let current = self.current()?;
        let library = current.library.as_deref().map(digest);
        let desktop = current.desktop.as_deref().map(digest);
        let result = if library == entry.library_before && desktop == entry.desktop_before {
            Outcome::Original
        } else {
            ensure!(library == Some(entry.library_after), "{CONFLICT}");
            if desktop != Some(entry.desktop_after) {
                ensure!(desktop == entry.desktop_before, "{CONFLICT}");
                let staged = serde_json::to_vec_pretty(&entry.settings)?;
                ensure!(digest(&staged) == entry.desktop_after, "{CONFLICT}");
                Preferences::decode(Some(&staged))?;
                persist_checked(&self.desktop, current.desktop.as_deref(), &entry.settings)?;
            }
            Outcome::Saved
        };
        ensure!(fs::read(&pending)? == bytes, "{CONFLICT}");
        fs::remove_file(pending)?;
        Ok(result)
    }

    fn verify(&self, previous: &Contents) -> Result<Revision> {
        let (current, desktop) = self.verify_library(&previous.library)?;
        ensure!(desktop == previous.desktop, "{CHANGED}");
        Ok(current)
    }

    fn verify_library(&self, previous: &Library) -> Result<(Revision, Preferences)> {
        ensure!(
            !pending_workspace(&self.desktop).try_exists()?,
            "{CONFLICT}"
        );
        let current = self.current()?;
        let library: Library = match &current.library {
            Some(bytes) => serde_json::from_slice(bytes)?,
            None => Library::default(),
        };
        ensure!(&library == previous, "{CHANGED}");
        let desktop = Preferences::decode(current.desktop.as_deref())?;
        Ok((current, desktop))
    }

    fn replace(
        &self,
        current: Revision,
        before: &Contents,
        after: &Contents,
        boundary: impl FnMut(Boundary) -> Result<()>,
    ) -> Result<()> {
        self.replace_bundle(current, before, after, false, boundary)
    }

    fn replace_bundle(
        &self,
        current: Revision,
        before: &Contents,
        after: &Contents,
        fresh: bool,
        mut boundary: impl FnMut(Boundary) -> Result<()>,
    ) -> Result<()> {
        if !fresh && before.desktop == after.desktop {
            return persist_checked(&self.library, current.library.as_deref(), &after.library);
        }
        let settings = after.desktop.portable_preferences()?;
        let staged = serde_json::to_vec_pretty(settings.as_ref())?;
        ensure!(
            Preferences::decode(Some(&staged))? == after.desktop,
            "{CHANGED}"
        );
        if !fresh && before.library == after.library {
            return persist_checked(&self.desktop, current.desktop.as_deref(), settings.as_ref());
        }
        let journal = Journal {
            version: 1,
            library_before: current.library.as_deref().map(digest),
            library_after: digest(&serde_json::to_vec_pretty(&after.library)?),
            desktop_before: current.desktop.as_deref().map(digest),
            desktop_after: digest(&staged),
            settings: Box::new(settings.into_owned()),
            affected: repair::Affected::between(&before.library, &after.library),
        };
        let pending = pending_workspace(&self.desktop);
        let bytes = serde_json::to_vec_pretty(&journal)?;
        persist_checked(&pending, None, &journal)?;
        boundary(Boundary::Prepared)?;
        ensure!(
            read_optional(&self.desktop)? == current.desktop,
            "{CONFLICT}"
        );
        persist_checked(&self.library, current.library.as_deref(), &after.library)?;
        boundary(Boundary::Library)?;
        persist_checked(&self.desktop, current.desktop.as_deref(), &journal.settings)?;
        boundary(Boundary::Desktop)?;
        ensure!(self.resolve(&bytes)? == Outcome::Saved, "{CONFLICT}");
        Ok(())
    }

    fn save(
        &self,
        model: &Model,
        before: &Contents,
        after: &Contents,
        snapshot: impl FnOnce(&Revision) -> Result<()>,
    ) -> Result<()> {
        after.library.validate(model)?;
        let _locks = self.locks()?;
        let current = self.verify(before)?;
        snapshot(&current)?;
        ensure!(self.current()? == current, "{CHANGED}");
        let mut prepared = false;
        if let Err(error) = self.replace(current, before, after, |_| {
            prepared = true;
            Ok(())
        }) {
            // A transient write error may arrive after the replacement. Read
            // the checked state back before deciding what to tell the editor.
            if prepared
                && let Some(bytes) = read_optional(&pending_workspace(&self.desktop))?
                && self.resolve(&bytes).context(repair::Interrupted)? == Outcome::Saved
            {
                return Ok(());
            }
            return Err(error);
        }
        Ok(())
    }
}

/// Keep desktop and CLI imports in the selected unit's directory. No locks or
/// recovery on preview. Only an import that adds macros can revive a shortcut.
pub(crate) struct ImportTarget(PathBuf);

impl ImportTarget {
    pub(crate) fn current() -> Result<Self> {
        Ok(Self(
            crate::catalog::units::directory()?.join("desktop.json"),
        ))
    }

    pub(crate) fn macro_links(&self) -> Result<std::collections::BTreeSet<String>> {
        let bytes = read_optional(&self.0)?;
        Ok(Preferences::decode(bytes.as_deref())?.macro_links())
    }

    pub(crate) fn save(self, model: &Model, before: &Library, after: &Library) -> Result<()> {
        if after.macros.len() <= before.macros.len() {
            return after.save(model, before);
        }

        // Recheck shortcuts *after* taking both workspace locks. A shortcut
        // added elsewhere during review must stay dormant, even if it points
        // to the exact revision about to be imported.
        after.validate(model)?;
        let files = Files::for_desktop(&self.0, model)?;
        let _locks = files.locks()?;
        let (current, desktop) = files.verify_library(before)?;
        ensure!(
            after.preserves_macro_links(before, Some(&desktop.macro_links())),
            "{CHANGED}"
        );
        persist_checked(&files.library, current.library.as_deref(), after)
    }
}

pub(super) fn recover(path: &Path) -> Result<()> {
    let pending = pending_workspace(path);
    if !pending.try_exists()? {
        return Ok(());
    }
    let files = Files::for_desktop(path, default_route().model)?;
    let _locks = files.locks()?;
    if pending.try_exists()? {
        ensure!(fs::symlink_metadata(&pending)?.is_file(), "{CONFLICT}");
        files
            .resolve(&fs::read(pending)?)
            .context(repair::Interrupted)?;
    }
    Ok(())
}

pub(super) fn interrupted(error: &anyhow::Error) -> bool {
    error.is::<repair::Interrupted>()
}

// Use the editor PID in journal references and portable restore callbacks.
// Model IDs alone would merge the two Naga V3 owners of a common name.
fn profile_group(pid: u16) -> Group {
    match pid {
        WIRED => Group::Dedicated(Target::Mouse),
        DOCK => Group::Dedicated(Target::Dock),
        crate::ui::switching::NAGA_BLE => Group::Catalog(WIRED),
        model => Group::Catalog(model),
    }
}

impl Preferences {
    fn follow_profile(&mut self, before: &Contents, group: Group, old: &str, new: Option<&str>) {
        let model = group.model();
        // A renamed or recreated profile needs a fresh shortcut authorization.
        if self
            .hybrid_startup
            .as_ref()
            .is_some_and(|grant| grant.references(group, old))
        {
            self.hybrid_startup = None;
        }
        self.hybrid_profile_startups
            .retain(|grant| !grant.references(group, old));
        self.active_profiles
            .retain(|unit, choice| choice.follow(unit, group, old, new));
        if let Group::Dedicated(target) = group {
            self.mouse_settings
                .retain_mut(|s| s.follow(target, old, new));
        } else {
            reconnect::follow_settings(&mut self.device_restore, model, old, new);
        }
        self.local_playback.retain(|pid, plan| {
            if group.owns_connection(*pid) {
                if plan.selection().is_none()
                    && let Some(set) = before.library.products.get(&model)
                {
                    plan.select(&set.selected);
                }
                plan.follow(old, new);
            }
            !plan.empty()
        });
        self.media_rows.retain(|pid, entries| {
            if group.owns_connection(*pid)
                && entries.remove(old)
                && let Some(name) = new
            {
                entries.insert(name.to_owned());
            }
            !entries.is_empty()
        });
        let Some(model) = group.link_id() else {
            return;
        };
        let target = crate::studio::Output::model(model);
        self.startup_lighting
            .retain(|output, approval| *output != target || approval.follow(old, new));
        self.imported_games
            .retain_mut(|g| g.follow_profile(model, old, new));
        for (id, game) in &mut self.games {
            game_keys::follow_profile(game, model, old, new);
            if new.is_none()
                && !game.direct_slots.contains(&model)
                && let Some(slot) = game.devices.get(&model)
            {
                let alias = if model == WIRED {
                    before.library.onboard.get(&slot.id)
                } else {
                    before
                        .library
                        .products
                        .get(&model)
                        .and_then(|s| s.onboard.get(&slot.id))
                };
                if alias.is_some_and(|n| n == old) {
                    game.devices.remove(&model);
                }
            }
            game.retain_approval(before.desktop.games.get(id));
        }
    }
}

enum Change {
    Restore {
        snapshot: Option<PathBuf>,
    },
    Profile {
        group: Group,
        old: String,
        new: Option<String>,
        active: bool,
    },
}

pub(in crate::ui) struct WorkspaceSave {
    model: &'static Model,
    path: PathBuf,
    before: Box<Contents>,
    after: Box<Contents>,
    change: Change,
    switches: Option<Box<switches::Review>>,
}

impl WorkspaceSave {
    pub(in crate::ui) fn review_action(&self) -> &'static str {
        if matches!(self.change, Change::Profile { new: None, .. }) {
            tr("Remove")
        } else {
            tr("Rename")
        }
    }

    pub(in crate::ui) fn needs_review(&self) -> bool {
        self.switches.is_some()
    }

    pub(in crate::ui) fn show_review(&self, ui: &mut Ui) {
        if let Some(review) = &self.switches {
            review.show(ui);
        }
    }

    pub(in crate::ui) fn verify_review(&self, app: &App) -> Result<()> {
        ensure!(
            app.load_error.is_none()
                && !app.devices.desktop_unavailable
                && app.desk.prefs.path()? == self.path
                && route(app.pid).model.key == self.model.key
                && app.library == self.before.library
                && app.desk.prefs.data == self.before.desktop,
            "{CHANGED}"
        );
        ensure!(
            self.switches.is_none() || !app.dirty(),
            "Save or discard your macro changes first."
        );
        Ok(())
    }

    pub(in crate::ui) fn write(&mut self) -> Result<()> {
        let files = Files::for_desktop(&self.path, self.model)?;
        files.save(self.model, &self.before, &self.after, |current| {
            if let Change::Restore { snapshot } = &mut self.change {
                *snapshot = Some(files.snapshot(current, None)?.keep());
            }
            Ok(())
        })
    }

    pub(in crate::ui) fn finish(self, app: &mut App) -> Result<Option<String>> {
        ensure!(
            app.load_error.is_none()
                && app.desk.prefs.path()? == self.path
                && route(app.pid).model.key == self.model.key
                && (app.library == self.before.library || app.library == self.after.library)
                && (app.desk.prefs.data == self.before.desktop
                    || app.desk.prefs.data == self.after.desktop),
            "{CHANGED}"
        );
        app.install_preferences(self.after.desktop);
        app.install_library_edit(self.after.library);
        if self.switches.is_some() {
            app.reload_renamed_switches(&self.before.library);
        }
        match self.change {
            Change::Restore { snapshot } => {
                let path = snapshot.context(CHANGED)?;
                return Ok(Some(trf!(
                    "Restored local items. Keep the private copy of your previous workspace at {0}",
                    path.display()
                )));
            }
            Change::Profile {
                group,
                old,
                new,
                active,
            } => {
                if let Group::Catalog(model) = group {
                    app.follow_restore_sessions(model, &old, new.as_deref());
                }
                if let Some(name) = new {
                    app.profile_renamed(group, &old, &name);
                } else {
                    app.profile_removed(group, &old, active);
                }
            }
        }
        Ok(None)
    }
}

impl App {
    pub(in crate::ui) fn save_profile_links(
        &mut self,
        mut library: Library,
        group: Group,
        old: &str,
        new: Option<&str>,
        active: bool,
    ) -> Result<()> {
        ensure!(
            self.load_error.is_none() && !self.devices.desktop_unavailable,
            "{CHANGED}"
        );
        let before = Box::new(Contents {
            library: self.library.clone(),
            desktop: self.desk.prefs.data.clone(),
        });
        let mut desktop = before.desktop.clone();
        desktop.follow_profile(&before, group, old, new);
        if let Some(editor) = group.link_id() {
            library.follow_switches(editor, old, new);
        }
        let switches =
            switches::Review::stage(&before.library, &mut library, &mut desktop, group, old, new);
        library.folders.record_new(&before.library, &library.macros);
        self.save_workspace(WorkspaceSave {
            model: route(self.pid).model,
            path: self.desk.prefs.path()?,
            before,
            after: Box::new(Contents { library, desktop }),
            switches,
            change: Change::Profile {
                group,
                old: old.into(),
                new: new.map(str::to_owned),
                active,
            },
        })
    }
}

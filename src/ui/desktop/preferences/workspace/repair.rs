//! An outside edit can prevent automatic recovery. Keep both edited files
//! and offer a checked removal of references whose owners are now uncertain.
use super::*;
use std::{collections::BTreeSet, io::Write};

#[derive(Debug)]
pub(super) struct Interrupted;
impl std::fmt::Display for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(CONFLICT)
    }
}
impl std::error::Error for Interrupted {}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Affected {
    names: BTreeSet<(u16, String)>,
    slots: BTreeSet<(u16, u8)>,
}

fn names(library: &Library) -> BTreeSet<(u16, String)> {
    library
        .profiles
        .iter()
        .map(|p| (Group::Dedicated(p.target).model(), p.name.clone()))
        .chain(library.products.iter().flat_map(|(&model, set)| {
            let pid = Group::Catalog(model).editor_pid();
            set.entries.keys().map(move |name| (pid, name.clone()))
        }))
        .collect()
}

impl Affected {
    pub(super) fn between(before: &Library, after: &Library) -> Self {
        let names = names(before)
            .symmetric_difference(&names(after))
            .cloned()
            .collect::<BTreeSet<_>>();
        let mut slots = BTreeSet::new();
        for (model, name) in &names {
            if profile_group(*model).link_id().is_none() {
                continue;
            }
            let banks = if *model == WIRED {
                &before.onboard
            } else if let Some(set) = before.products.get(model) {
                &set.onboard
            } else {
                continue;
            };
            slots.extend(
                banks
                    .iter()
                    .filter_map(|(&id, n)| (n == name).then_some((*model, id))),
            );
        }
        Self { names, slots }
    }

    fn detach(&self, before: &Contents) -> Preferences {
        let mut next = before.desktop.clone();
        for (pid, name) in &self.names {
            let group = profile_group(*pid);
            if let Some(editor) = group.link_id() {
                next.global
                    .retain(|link| !link.targets_local_profile(editor, name));
            }
            next.follow_profile(before, group, name, None);
        }
        for game in next.games.values_mut() {
            game.devices.retain(|model, slot| {
                game.direct_slots.contains(model) || !self.slots.contains(&(*model, slot.id))
            });
        }
        next
    }
}

pub(in crate::ui) struct WorkspaceRepair {
    files: Files,
    original: Revision,
    pending: Vec<u8>,
    affected: Affected,
    desktop: Preferences,
}

impl WorkspaceRepair {
    pub(in crate::ui) fn read(path: &Path) -> Result<Self> {
        let model = default_route().model;
        let files = Files::for_desktop(path, model)?;
        let _locks = files.locks()?;
        let marker = pending_workspace(path);
        ensure!(fs::symlink_metadata(&marker)?.is_file(), "{CONFLICT}");
        let pending = fs::read(marker)?;
        let journal: Journal = serde_json::from_slice(&pending)?;
        ensure!(journal.version == 1, "{CONFLICT}");
        let original = files.current()?;
        let library: Library = match &original.library {
            Some(bytes) => serde_json::from_slice(bytes)?,
            None => Library::default(),
        };
        library.validate(model)?;
        let desktop = Preferences::decode(original.desktop.as_deref())?;
        let affected = journal.affected;
        let desktop = affected.detach(&Contents { library, desktop });
        Ok(Self {
            files,
            original,
            pending,
            affected,
            desktop,
        })
    }

    pub(in crate::ui) fn show(&self, ui: &mut Ui) {
        heading(ui, tr("Review interrupted save"));
        caption(ui, tr(CONFLICT));
        ui.label(tr("Keep the current files and remove links and approvals for these profiles. A private local copy is saved first."));
        ScrollArea::vertical()
            .max_height(ui.ctx().content_rect().height() * 0.4)
            .show(ui, |ui| {
                for (model, name) in &self.affected.names {
                    ui.add(
                        Label::new(format!(
                            "{} · {name}",
                            crate::ui::profiles::editor_name(*model)
                        ))
                        .wrap(),
                    );
                }
            });
        ui.separator();
    }

    pub(in crate::ui) fn commit(self) -> Result<PathBuf> {
        let files = &self.files;
        let _locks = files.locks()?;
        let pending = pending_workspace(&files.desktop);
        let current = files.current()?;
        ensure!(
            fs::symlink_metadata(&pending)?.is_file()
                && fs::read(&pending)? == self.pending
                && current.library == self.original.library
                && current.desktop == self.original.desktop,
            "{CHANGED}"
        );
        let backup = files.snapshot(&current, Some(&self.pending))?;
        let desired = self.desktop.portable_preferences()?;
        let bytes = serde_json::to_vec_pretty(desired.as_ref())?;
        ensure!(
            Preferences::decode(Some(&bytes))? == self.desktop,
            "{CHANGED}"
        );
        let backup = backup.keep();
        ensure!(
            read_optional(&files.library)? == current.library
                && fs::read(&pending)? == self.pending,
            "{CHANGED}"
        );
        persist_checked(&files.desktop, current.desktop.as_deref(), desired.as_ref())?;
        ensure!(
            read_optional(&files.library)? == current.library
                && fs::read(&pending)? == self.pending,
            "{CHANGED}"
        );
        fs::remove_file(pending)?;
        Ok(backup)
    }
}

impl Files {
    /// Exact originals remain in the local configuration directory. They
    /// include private settings and never enter a portable archive.
    pub(super) fn snapshot(
        &self,
        current: &Revision,
        pending: Option<&[u8]>,
    ) -> Result<tempfile::TempDir> {
        let mut builder = tempfile::Builder::new();
        builder.prefix(if pending.is_some() {
            "workspace-before-repair-"
        } else {
            "workspace-before-restore-"
        });
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let backup = builder.tempdir_in(self.desktop.parent().context(CHANGED)?)?;
        let marker = pending_workspace(&self.desktop);
        for (path, bytes) in [
            (&self.library, current.library.as_deref()),
            (&self.desktop, current.desktop.as_deref()),
            (&marker, pending),
        ] {
            if let Some(data) = bytes {
                let copy_path = backup.path().join(path.file_name().context(CHANGED)?);
                let mut copy = tempfile::NamedTempFile::new_in(backup.path())?;
                copy.write_all(data)?;
                copy.as_file().sync_all()?;
                ensure!(
                    fs::read(copy.path())? == data,
                    "Could not verify the backup"
                );
                copy.persist_noclobber(&copy_path)?;
                ensure!(fs::read(&copy_path)? == data, "Could not verify the backup");
            }
        }
        Ok(backup)
    }
}

impl App {
    pub(in crate::ui) fn check_workspace_error(&mut self, error: &anyhow::Error) {
        if !interrupted(error) {
            return;
        }
        self.devices.desktop_unavailable = true;
        self.desk.prefs.interrupted = true;
        self.stop_foreground_inputs_for_exit();
        self.shortcuts.stop_for_exit();
        // This is temporary and must never replace the independently
        // edited preferences on disk. The journal blocks standalone saves.
        let mut safe = self.desk.prefs.data.clone();
        safe.games.clear();
        safe.global.clear();
        safe.stand = Default::default();
        safe.local_playback.clear();
        safe.device_restore.clear();
        safe.media_rows.clear();
        safe.mouse_settings.clear();
        safe.active_profiles.clear();
        safe.startup_lighting.clear();
        self.install_preferences(safe);
    }

    pub(in crate::ui) fn interrupted_workspace(&mut self, ui: &mut Ui) {
        if !self.desk.prefs.interrupted {
            return;
        }
        caption(ui, tr(CONFLICT));
        if command(ui, tr("Review interrupted save")).clicked()
            && let Ok(path) = self.desk.prefs.path()
        {
            self.review_interrupted_workspace(path);
        }
    }

    pub(in crate::ui) fn workspace_repaired(&mut self) {
        self.desk.prefs.interrupted = false;
        // Keep grants suspended until startup reads the repaired pair.
        self.devices.desktop_unavailable = true;
    }
}

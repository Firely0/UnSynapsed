//! Stage selected Synapse 3 drafts with the same reservations, recovery
//! snapshot and stale edit checks as an additive workspace restore.
use super::*;
use crate::{
    profile_file::backup,
    synapse::profiles::migration::{Source, Staged, Suggestion},
    ui::imports::{Fields, Pending},
};

pub(in crate::ui::desktop::preferences) struct Migration {
    pub source: Box<Source>,
    pub report: backup::Report,
    pub banks: Vec<(u16, String, String)>,
    pub fields: Fields,
    pub warnings: Vec<String>,
    pub games: Vec<Suggestion>,
    pub picks: BTreeMap<usize, ImportedLink>,
    changed: bool,
    save: WorkspaceSave,
}

impl Migration {
    pub fn choose(&mut self, i: usize, path: &Path) -> Result<()> {
        let row = self.games.get(i).context(CHANGED)?;
        let chosen = ImportedLink::choose(path, row)?;
        let prefs = &self.save.after.desktop;
        ensure!(
            !prefs
                .imported_games
                .iter()
                .any(|old| old.same_program(&chosen)),
            "This program is already awaiting review in Linked Games."
        );
        ensure!(
            !self
                .picks
                .iter()
                .any(|(&j, old)| i != j && old.same_program(&chosen)),
            "Choose a different application for each link."
        );
        ensure!(
            prefs.imported_games.len() + self.picks.len() < 512 || self.picks.contains_key(&i),
            "Review the pending links in Linked Games before adding more."
        );
        self.picks.insert(i, chosen);
        Ok(())
    }
    pub fn changed(&self) -> bool {
        self.changed || !self.picks.is_empty()
    }
    pub fn finish(mut self) -> Result<WorkspaceSave> {
        ensure!(self.changed(), "{CHANGED}");
        self.save
            .after
            .desktop
            .imported_games
            .extend(self.picks.into_values());
        Ok(self.save)
    }
}

impl App {
    pub(in crate::ui::desktop::preferences) fn review_legacy_profiles(
        &self,
        source: Box<Source>,
    ) -> Result<Pending<Box<Migration>>> {
        let path = self.desk.prefs.path()?;
        let model = route(self.pid).model;
        let before = Box::new(Contents {
            library: self.library.clone(),
            desktop: self.desk.prefs.data.clone(),
        });
        Pending::spawn_cancellable(move |flag| {
            let Staged {
                merged,
                fields,
                games,
                warnings,
            } = before.with_destination(|destination| {
                source.stage(destination, || {
                    flag.load(std::sync::atomic::Ordering::Relaxed)
                })
            })?;
            let backup::Merged {
                library,
                new_scenes,
                new_studio,
                report,
                banks,
            } = merged;
            let mut desktop = before.desktop.clone();
            desktop.scenes.extend(new_scenes);
            desktop.timelines.extend(new_studio);
            let staged = serde_json::to_vec_pretty(desktop.portable_preferences()?.as_ref())?;
            ensure!(Preferences::decode(Some(&staged))? == desktop, "{CHANGED}");
            let changed = library != before.library || desktop != before.desktop;
            let save = WorkspaceSave {
                model,
                path,
                before,
                after: Box::new(Contents { library, desktop }),
                switches: None,
                change: Change::Restore { snapshot: None },
            };
            let mut panel = Fields::default();
            panel.review = fields;
            Ok(Box::new(Migration {
                source,
                report,
                banks,
                fields: panel,
                games,
                warnings,
                picks: BTreeMap::new(),
                changed,
                save,
            }))
        })
    }
}

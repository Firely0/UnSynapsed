//! Portable data always starts in a fresh workspace. Only a successful
//! review can create a local folder with both settings files.
use super::*;
use crate::profile_file::backup;
use crate::ui::imports::Pending;

pub(in crate::ui::desktop::preferences) fn restore_folder(
    folder: &Path,
    review: backup::Restore,
) -> Result<PathBuf> {
    ensure!(
        !review.report.included.empty(),
        "No portable items to export."
    );
    let after = Contents {
        library: review.library,
        desktop: Preferences {
            scenes: review.scenes,
            timelines: review.studio,
            ..Default::default()
        },
    };
    let model = default_route().model;
    after.library.validate(model)?;
    let dir = backup::restore_folder(folder)?;
    let files = Files::for_desktop(&dir.path().join("desktop.json"), model)?;
    let before = Contents {
        library: Library::default(),
        desktop: Preferences::default(),
    };
    {
        let _locks = files.locks()?;
        let current = files.verify(&before)?;
        ensure!(
            current.library.is_none() && current.desktop.is_none(),
            "{CHANGED}"
        );
        // Write a complete pair even for a scene-only or macro-only archive.
        files.replace_bundle(current, &before, &after, true, |_| Ok(()))?;
        files.verify(&after)?;
    }
    Ok(dir.keep())
}

impl Preferences {
    fn profile_linked(&self, model: u16, name: &str) -> bool {
        let same = |pid: u16| PRODUCTS.get(&pid).is_some_and(|p| p.model == model);
        let output = crate::studio::Output::model(model);
        let dedicated = match model {
            WIRED => Some(Target::Mouse),
            DOCK => Some(Target::Dock),
            _ => None,
        };
        self.global
            .iter()
            .any(|link| link.targets_local_profile(model, name))
            || self
                .local_playback
                .iter()
                .any(|(&pid, approval)| same(pid) && approval.references(name))
            || self
                .media_rows
                .iter()
                .any(|(&pid, names)| same(pid) && names.contains(name))
            || self
                .device_restore
                .values()
                .any(|device| same(device.pid) && device.profiles.contains_key(name))
            || self
                .active_profiles
                .values()
                .any(|choice| choice.references(model, name))
            || dedicated.is_some_and(|target| {
                self.mouse_settings
                    .iter()
                    .any(|saved| saved.references(target, name))
            })
            || self
                .startup_lighting
                .get(&output)
                .is_some_and(|s| s.scope.profile.as_deref() == Some(name))
            || self.imported_games.iter().any(|g| {
                g.profiles
                    .iter()
                    .any(|p| p.model == model && p.profile == name)
            })
            || self.games.values().any(|game| {
                game.local_inputs()
                    .any(|k| k.model == model && k.profile == name)
                    || game
                        .profile_lighting
                        .get(&output)
                        .is_some_and(|n| n == name)
            })
    }
}

pub(in crate::ui::desktop::preferences) struct Merge {
    pub report: backup::Report,
    pub banks: Vec<(u16, String, String)>,
    pub save: Option<WorkspaceSave>,
}

impl Contents {
    pub(super) fn with_destination<T>(
        &self,
        stage: impl FnOnce(backup::Destination<'_>) -> Result<T>,
    ) -> Result<T> {
        let prefs = &self.desktop;
        let destination = backup::Destination {
            library: &self.library,
            scenes: &prefs.scenes,
            studio: &prefs.timelines,
            macro_links: prefs
                .global
                .iter()
                .filter_map(|link| link.macro_name())
                .chain(prefs.stand.macro_names())
                .map(str::to_owned)
                .collect(),
            profile_linked: &|id, name| prefs.profile_linked(id, name),
            scene_linked: &|name| prefs.scene_linked(name) || prefs.suggested_scene(name),
        };
        stage(destination)
    }
}

impl App {
    pub(in crate::ui::desktop::preferences) fn review_merge(
        &self,
        review: Box<backup::Restore>,
    ) -> Result<Pending<Box<Merge>>> {
        let path = self.desk.prefs.path()?;
        let model = route(self.pid).model;
        let before = Box::new(Contents {
            library: self.library.clone(),
            desktop: self.desk.prefs.data.clone(),
        });
        Pending::spawn_cancellable(move |flag| {
            let prefs = &before.desktop;
            let backup::Merged {
                library,
                new_scenes,
                new_studio,
                report,
                banks,
            } = before.with_destination(|destination| {
                review.merge(destination, || {
                    flag.load(std::sync::atomic::Ordering::Relaxed)
                })
            })?;
            let save =
                if new_scenes.is_empty() && new_studio.is_empty() && library == before.library {
                    None
                } else {
                    let mut desktop = prefs.clone();
                    desktop.scenes.extend(new_scenes);
                    desktop.timelines.extend(new_studio);
                    let staged =
                        serde_json::to_vec_pretty(desktop.portable_preferences()?.as_ref())?;
                    ensure!(Preferences::decode(Some(&staged))? == desktop, "{CHANGED}");
                    Some(WorkspaceSave {
                        model,
                        path,
                        before,
                        after: Box::new(Contents { library, desktop }),
                        switches: None,
                        change: Change::Restore { snapshot: None },
                    })
                };
            Ok(Box::new(Merge {
                report,
                banks,
                save,
            }))
        })
    }
}

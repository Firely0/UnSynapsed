//! Review Synapse 3 applications before adding a link. Even an empty Games
//! entry starts watching for the program, so suggestions live outside Games.
use super::*;
use crate::{
    games::LocalKeys, programs::same_path, studio::Output, synapse::profiles::migration::Suggestion,
};
use anyhow::{Context as _, Result, ensure};
use devices::Part;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::ui) struct ImportedLink {
    pub program: PathBuf,
    pub profiles: Vec<LocalKeys>,
    pub scenes: Vec<String>,
}

impl ImportedLink {
    pub fn choose(path: &Path, source: &Suggestion) -> Result<Self> {
        ensure!(crate::storage::local(path), "Choose a local application");
        let mut rule = Game::new_link();
        let filename = rule.target(path.to_str().context("Choose a local application")?)?;
        let expected = source
            .filename
            .as_deref()
            .context("Choose a local application")?;
        let native = if cfg!(windows) {
            expected
        } else {
            expected.rsplit_once('.').map_or(expected, |(stem, _)| stem)
        };
        ensure!(
            expected.eq_ignore_ascii_case(&filename) || native.eq_ignore_ascii_case(&filename),
            "Choose the application with the matching file name."
        );
        let link = Self {
            program: rule.program.context("Choose a local application")?,
            profiles: source
                .profiles
                .iter()
                .map(|p| LocalKeys {
                    model: p.model,
                    profile: p.name.clone(),
                })
                .collect(),
            scenes: source.scenes.clone(),
        };
        ensure!(link.valid(), "Invalid game selection");
        Ok(link)
    }

    pub fn valid_all(links: &[Self]) -> bool {
        let mut paths = BTreeSet::new();
        links.len() <= 512
            && links.iter().all(|link| {
                #[cfg(windows)]
                let key = link
                    .program
                    .to_string_lossy()
                    .replace('/', "\\")
                    .to_ascii_lowercase();
                #[cfg(not(windows))]
                let key = &link.program;
                link.valid() && paths.insert(key)
            })
    }

    fn valid(&self) -> bool {
        let label =
            |s: &str| !s.trim().is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control);
        let mut models = BTreeSet::new();
        self.program.is_absolute()
            && self.program.to_str().is_some_and(|path| {
                path.len() <= 4096
                    && !path.chars().any(char::is_control)
                    && crate::programs::basename(path).is_some()
            })
            && self.profiles.len() <= 512
            && self.scenes.len() <= 256
            && !self.empty()
            && self
                .profiles
                .iter()
                .all(|p| p.model != 0 && label(&p.profile) && models.insert(p.model))
            && self.scenes.iter().all(|s| label(s))
    }

    pub fn same_program(&self, other: &Self) -> bool {
        same_path(&self.program, &other.program)
    }
    fn empty(&self) -> bool {
        self.profiles.is_empty() && self.scenes.is_empty()
    }
    pub fn follow_profile(&mut self, model: u16, old: &str, new: Option<&str>) -> bool {
        self.profiles.retain_mut(|p| {
            if p.model == model && p.profile == old {
                let Some(name) = new else { return false };
                p.profile = name.into();
            }
            true
        });
        !self.empty()
    }
    pub fn follow_scene(&mut self, old: &str, new: Option<&str>) -> bool {
        self.scenes.retain_mut(|s| {
            if s == old {
                let Some(name) = new else { return false };
                *s = name.into();
            }
            true
        });
        !self.empty()
    }
    pub(super) fn reviewed(&self, game: &Game) -> Result<()> {
        ensure!(
            game.program
                .as_deref()
                .is_some_and(|p| same_path(p, &self.program)),
            "Keep the reviewed program or cancel this link."
        );
        ensure!(
            game.linked(),
            "Choose a profile or lighting before saving this link."
        );
        Ok(())
    }

    pub(super) fn options(
        &self,
        ui: &mut Ui,
        game: &mut Game,
        keys: &[LocalKeys],
        mice: &[LocalKeys],
        lights: &[lighting::Choices],
    ) {
        overline(ui, tr("SYNAPSE 3 SUGGESTIONS"));
        caption(
            ui,
            tr("Choose what to link, then save. Inputs need a separate approval."),
        );
        for key in &self.profiles {
            ui.push_id(key.model, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{} · {}", device_name(key.model), key.profile));
                    let mouse = mice.contains(key);
                    if mouse || keys.contains(key) {
                        let part = Part::Input(key.clone(), mouse);
                        if ui
                            .add_enabled(part.can_add(game), Button::new(tr("Use as input")))
                            .clicked()
                        {
                            part.add(game);
                        }
                    }
                    let output = Output::model(key.model);
                    if lights
                        .iter()
                        .any(|c| c.target == output && c.profiles.contains(&key.profile))
                    {
                        let part = Part::Lighting(output, key.profile.clone());
                        if ui
                            .add_enabled(part.can_add(game), Button::new(tr("Use lighting")))
                            .clicked()
                        {
                            part.add(game);
                        }
                    }
                });
            });
        }
        for scene in &self.scenes {
            ui.push_id(scene, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(trf!("Scene · {0}", scene));
                    for available in lights.iter().filter(|c| c.scenes.contains(scene)) {
                        let output = available.target;
                        let open = !game.removed
                            && !game.scenes.contains_key(&output)
                            && !game.profile_lighting.contains_key(&output);
                        if ui.add_enabled(open, Button::new(available.label)).clicked() {
                            game.scenes.insert(output, scene.clone());
                        }
                    }
                });
            });
        }
        caption(
            ui,
            tr(
                "Only available actions are shown. Clear an existing choice below before replacing it.",
            ),
        );
    }
}

impl App {
    fn review_imported_game(&mut self, link: ImportedLink) {
        let original = self
            .game_links()
            .iter()
            .find(|(_, game)| {
                game.program
                    .as_deref()
                    .is_some_and(|p| same_path(p, &link.program))
            })
            .map(|(id, _)| id.clone());
        if original
            .as_ref()
            .is_some_and(|id| self.game_links()[id].removed)
        {
            self.info("Removed games keep their links paused until you restore them.");
            return;
        }
        self.edit_game(original);
        if self.games.draft.original.is_none() {
            self.games.draft.name = link.program.display().to_string();
        }
        self.games.draft.imported = Some(link);
    }
    pub(super) fn imported_game_choices(&mut self, ui: &mut Ui) {
        let rows = self.imported_game_links();
        if rows.is_empty() {
            return;
        }
        let mut edit = None;
        let mut dismiss = None;
        ui.collapsing(
            trf!("Synapse 3 links awaiting review ({0})", rows.len()),
            |ui| {
                caption(
                    ui,
                    tr("These suggestions are off. Review each program before saving a link."),
                );
                for (i, row) in rows.iter().enumerate() {
                    ui.push_id(i, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if command(ui, tr("Review")).clicked() {
                                edit = Some(row.clone());
                            }
                            if command(ui, tr("Dismiss")).clicked() {
                                dismiss = Some(row.clone());
                            }
                            ui.label(row.program.display().to_string());
                        });
                    });
                }
            },
        );
        if let Some(link) = dismiss {
            self.dismiss_imported_link(&link);
        } else if let Some(link) = edit {
            self.review_imported_game(link);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn suggestion(path: PathBuf) -> ImportedLink {
        ImportedLink {
            program: path,
            profiles: vec![LocalKeys {
                model: NAGA_V2,
                profile: "Desk".into(),
            }],
            scenes: vec!["Evening".into()],
        }
    }

    #[test]
    fn exact_paths_dismissal_and_removed_games_never_inherit_a_preselected_action() {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let mut app = App::workspace(&Context::default());
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            app.test_desktop(&dir);
            let link = suggestion(dir.path().join("title.exe"));
            let other = suggestion(dir.path().join("second/title.exe"));
            let mut rule = Game::new_link();
            rule.program = Some(other.program.clone());
            rule.removed = true;
            assert!(app.save_game_links([("title.exe".into(), rule.clone())].into()));
            app.review_imported_game(other.clone());
            assert!(!app.desk.games_open);
            app.review_imported_game(link.clone());
            assert!(app.desk.games_open);
            let draft = &app.games.draft;
            assert!(draft.original.is_none());
            assert_eq!(draft.name, link.program.display().to_string());
            assert!(!draft.rule.linked());
            assert_eq!(draft.imported.as_ref(), Some(&link));
            rule.removed = false;
            rule.program = Some(link.program.clone());
            assert!(link.reviewed(&rule).is_err());
            let choice = Part::Input(link.profiles[0].clone(), true);
            assert!(choice.add(&mut rule));
            assert!(link.reviewed(&rule).is_ok());
            assert!(other.reviewed(&rule).is_err());
            assert!(rule.local_approval.is_none());
            // A stale dialog cannot consume a dismissed suggestion.
            assert!(!app.commit_game_links([("title.exe".into(), rule)].into(), Some(&link)));
            assert!(app.game_links()["title.exe"].removed);
            assert!(script.next_request().is_none());
        })
    }

    #[test]
    fn suggestions_follow_the_selected_models_and_scene_names_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut row = suggestion(dir.path().join("title.exe"));
        assert!(row.follow_profile(WIRED, "Desk", None));
        assert!(row.follow_scene("Evening", Some("Night")));
        assert!(row.follow_scene("Evening", None));
        assert_eq!(row.scenes, ["Night"]);
        assert!(row.follow_profile(NAGA_V2, "Desk", None));
        assert!(!row.follow_scene("Night", None));
        assert!(!row.valid());
    }
}

//! Read-only storefront suggestions. No discovered item enters the saved Game
//! map, monitor, input permissions or profile rules before an explicit Save.
use super::*;
use crate::games::installed::{self, HiddenGame, HiddenGames, Identity, Install, Results};
use std::sync::mpsc::{self, Receiver, TryRecvError};

const REFRESH: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(super) struct State {
    pending: Option<Receiver<Results>>,
    last: Option<Instant>,
    pub(super) games: Vec<Install>,
    pub(super) art: covers::DiscoveryCache,
    pub(super) failed: bool,
    pub(super) truncated: bool,
    pub(super) store: Option<&'static str>,
}

impl State {
    pub(super) fn scanning(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn refresh(&mut self, ctx: &Context) {
        if self.pending.is_some() || unsynapsed_engine::TEST_SUPPORT {
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let wake = ctx.clone();
        self.last = Some(Instant::now());
        self.failed = false;
        match std::thread::Builder::new()
            .name("game-discovery".into())
            .spawn(move || {
                let _ = tx.send(installed::discover_games());
                wake.request_repaint();
            }) {
            Ok(_) => self.pending = Some(rx),
            Err(_) => self.failed = true,
        }
    }

    pub(super) fn poll(&mut self, ctx: &Context, visible: bool) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(results) => {
                    self.pending = None;
                    self.last = Some(Instant::now());
                    self.truncated = results.truncated;
                    if self.games != results.games {
                        self.art = Default::default();
                    }
                    self.games = results.games;
                    if self
                        .store
                        .is_some_and(|store| !self.games.iter().any(|g| g.store == store))
                    {
                        self.store = None;
                    }
                }
                Err(TryRecvError::Empty) => (),
                Err(TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.failed = true;
                }
            }
        }
        if self.last.is_none() || visible && self.last.is_some_and(|t| t.elapsed() >= REFRESH) {
            self.refresh(ctx);
        }
        if visible && self.pending.is_none() {
            let delay = self
                .last
                .map_or(REFRESH, |last| REFRESH.saturating_sub(last.elapsed()));
            ctx.request_repaint_after(delay);
        }
    }

    pub(super) fn visible(
        &self,
        saved: &crate::games::Games,
        hidden: &HiddenGames,
        filter: &str,
        store: Option<&str>,
    ) -> Vec<usize> {
        let filter = filter.trim().to_lowercase();
        self.games
            .iter()
            .enumerate()
            .filter(|(_, game)| {
                let id = game.discovery_id();
                !hidden.contains_key(&id)
                    && store.is_none_or(|store| game.store == store)
                    && (filter.is_empty()
                        || game.title.to_lowercase().contains(&filter)
                        || game.store.to_lowercase().contains(&filter)
                        || game
                            .folder
                            .to_string_lossy()
                            .to_lowercase()
                            .contains(&filter)
                        || game
                            .executable
                            .as_ref()
                            .is_some_and(|p| p.to_string_lossy().to_lowercase().contains(&filter))
                        || match &game.identity {
                            Identity::Steam(id) => id.to_string() == filter,
                            Identity::Gog(id) => id.to_string() == filter,
                            Identity::Riot(id) => *id == filter,
                            _ => false,
                        })
                    && !saved
                        .iter()
                        .any(|(key, rule)| self.same_installation(game, &id, key, rule))
            })
            .map(|(index, _)| index)
            .collect()
    }

    fn same_installation(&self, game: &Install, id: &str, key: &str, rule: &Game) -> bool {
        use crate::programs::same_path;
        if rule.discovery_id.as_deref() == Some(id) {
            return true;
        }
        // Even removed and name-only rules reserve their original target.
        if let Some(program) = &game.executable
            && rule.program.as_ref().map_or_else(
                || {
                    program
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case(key))
                },
                |saved| same_path(saved, program),
            )
        {
            return true;
        }
        // Explicit provenance separates games sharing the same directory.
        if rule.discovery_id.is_some() {
            return false;
        }
        let Some(program) = &rule.program else {
            return false;
        };
        // Legacy links may use a manually chosen executable rather than the
        // manifest's launcher. Match only a unique title in the same folder,
        // or an unambiguous folder-only suggestion. Never retarget the rule.
        let inside = program
            .ancestors()
            .skip(1)
            .any(|parent| same_path(parent, &game.folder));
        if !inside {
            return false;
        }
        let same_folder = self
            .games
            .iter()
            .filter(|other| same_path(&other.folder, &game.folder));
        if game.executable.is_none() && same_folder.clone().count() == 1 {
            return true;
        }
        rule.title(key).eq_ignore_ascii_case(&game.title)
            && same_folder
                .filter(|other| other.title.eq_ignore_ascii_case(&game.title))
                .count()
                == 1
    }

    pub(super) fn source_for(&self, key: &str, rule: &Game) -> Option<&Install> {
        if let Some(id) = &rule.discovery_id {
            return self
                .games
                .iter()
                .find(|game| game.discovery_id() == id.as_str());
        }
        let mut matching = self
            .games
            .iter()
            .filter(|game| self.same_installation(game, "", key, rule));
        let first = matching.next()?;
        matching.next().is_none().then_some(first)
    }

    pub(super) fn matching_discovery(&self, key: &str, rule: &Game) -> Option<String> {
        let mut matches = self.games.iter().filter_map(|game| {
            let id = rule.discovery_id.as_ref().map(|_| game.discovery_id());
            self.same_installation(game, id.as_deref().unwrap_or(""), key, rule)
                .then(|| id.unwrap_or_else(|| game.discovery_id()))
        });
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }

    pub(super) fn mark_removed(&self, key: &str, rule: &mut Game) {
        if rule.discovery_id.is_none() {
            rule.discovery_id = self.matching_discovery(key, rule);
        }
        rule.removed = true;
    }

    pub(super) fn remember_removed(&self, hidden: &mut HiddenGames, key: &str, rule: &Game) {
        let Some(id) = rule
            .discovery_id
            .clone()
            .or_else(|| self.matching_discovery(key, rule))
        else {
            return;
        };
        let entry = self
            .games
            .iter()
            .find(|game| game.discovery_id() == id)
            .map(hidden_game)
            .unwrap_or_else(|| HiddenGame {
                // A saved game may be deleted while its storefront is offline.
                title: rule.title(key).chars().take(64).collect(),
                store: String::new(),
            });
        hidden.insert(id, entry);
    }
}

fn hidden_game(game: &Install) -> HiddenGame {
    HiddenGame {
        title: game.title.clone(),
        store: game.store.into(),
    }
}

impl App {
    pub(super) fn hide_discovered_game(&mut self, game: &Install) -> bool {
        let mut hidden = self.hidden_discoveries().clone();
        hidden.insert(game.discovery_id(), hidden_game(game));
        self.save_hidden_discoveries(hidden)
    }

    pub(super) fn restore_discovered_game(&mut self, id: &str) -> bool {
        let mut hidden = self.hidden_discoveries().clone();
        hidden.remove(id);
        self.save_hidden_discoveries(hidden)
    }

    pub(super) fn edit_discovered_game(&mut self, ctx: &Context, game: Install) {
        self.edit_game(None);
        self.games.draft.choose_install(ctx, game);
        // Automatic discovery has already filtered ordinary Windows apps.
        self.games.draft.rule.category = Some(Category::Game);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn game(title: &str, id: u32, exe: Option<&str>) -> Install {
        Install {
            title: title.into(),
            store: "Steam",
            identity: Identity::Steam(id),
            folder: PathBuf::from("Games/Shared"),
            executable: exe.map(PathBuf::from),
            cover: None,
            icon: None,
        }
    }

    #[test]
    fn exact_programs_and_removed_links_are_not_duplicated() {
        let state = State {
            games: vec![
                game("First", 1, Some("Games/Shared/one.exe")),
                game("Second", 2, Some("Games/Shared/two.exe")),
            ],
            ..Default::default()
        };
        let saved = BTreeMap::from([(
            "one.exe".into(),
            Game {
                program: Some("Games/Shared/one.exe".into()),
                removed: true,
                ..Game::new_link()
            },
        )]);
        let hidden = HiddenGames::new();
        assert_eq!(state.visible(&saved, &hidden, "", None), [1]);
        assert_eq!(state.visible(&saved, &hidden, "Second", None), [1]);
        assert!(state.visible(&saved, &hidden, "First", None).is_empty());
        assert_eq!(state.visible(&saved, &hidden, "Steam", None), [1]);
        assert!(state.visible(&saved, &hidden, "", Some("GOG")).is_empty());
        assert!(saved["one.exe"].removed);
    }

    #[test]
    fn refreshed_snapshot_removes_uninstalled_suggestions_only() {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut state = State {
            games: vec![game("First", 1, None), game("Second", 2, None)],
            pending: Some(rx),
            store: Some("Other"),
            ..Default::default()
        };
        tx.send(Results {
            games: vec![game("Second", 2, None)],
            ..Default::default()
        })
        .unwrap();
        state.poll(&Context::default(), false);
        assert_eq!(state.games.len(), 1);
        assert_eq!(state.games[0].title, "Second");
        assert!(state.store.is_none());
        assert!(!state.scanning());
    }

    #[test]
    fn shared_folder_does_not_hide_unrelated_titles_or_add_links() {
        let state = State {
            games: vec![game("First", 1, None), game("Second", 2, None)],
            ..Default::default()
        };
        let saved = BTreeMap::from([(
            "one.exe".into(),
            Game {
                title: "First".into(),
                program: Some("Games/Shared/one.exe".into()),
                ..Game::new_link()
            },
        )]);
        let hidden = HiddenGames::new();
        assert_eq!(state.visible(&saved, &hidden, "", None), [1]);
        assert_eq!(state.visible(&BTreeMap::new(), &hidden, "", None), [0, 1]);
        assert_eq!(saved.len(), 1);
        assert!(saved["one.exe"].local_approval.is_none());
    }
    #[test]
    fn old_manual_executable_matches_the_unique_store_title_without_retargeting() {
        let state = State {
            games: vec![
                game("First", 1, Some("Games/Shared/launcher.exe")),
                game("Second", 2, Some("Games/Shared/other.exe")),
            ],
            ..Default::default()
        };
        let mut rule = Game {
            program: Some("Games/Shared/bin/chosen.exe".into()),
            title: "First".into(),
            ..Game::new_link()
        };
        let id = state.games[0].discovery_id();
        assert_eq!(
            state.matching_discovery("chosen.exe", &rule),
            Some(id.clone())
        );
        state.mark_removed("chosen.exe", &mut rule);
        assert!(rule.removed);
        assert_eq!(rule.discovery_id, Some(id));
        assert_eq!(rule.program, Some("Games/Shared/bin/chosen.exe".into()));
        let saved = BTreeMap::from([("chosen.exe".into(), rule)]);
        assert_eq!(state.visible(&saved, &HiddenGames::new(), "", None), [1]);
    }

    #[test]
    fn manual_program_and_profile_survive_refresh_and_restart() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let mut install = game("First", 1, Some("Games/Shared/launcher.exe"));
        let id = install.discovery_id();
        let program = dir.path().join("chosen.exe");
        let mut rule = Game {
            title: "My custom title".into(),
            program: Some(program),
            discovery_id: Some(id.clone()),
            ..Game::new_link()
        };
        rule.devices.insert(1, Slot::named(1, "Game profile"));
        let saved = BTreeMap::from([("chosen.exe".into(), rule.clone())]);
        assert!(app.save_game_links(saved.clone()));

        // The storefront may report a different launcher after a refresh.
        install.executable = Some("Games/Shared/updated.exe".into());
        install.title = "Renamed storefront title".into();
        let (tx, rx) = mpsc::sync_channel(1);
        app.games.discovery.pending = Some(rx);
        tx.send(Results {
            games: vec![install.clone(), game("Second", 2, None)],
            ..Default::default()
        })
        .unwrap();
        app.games.discovery.poll(&ctx, false);
        assert_eq!(install.discovery_id(), id);
        assert_eq!(app.game_links(), &saved);
        assert_eq!(
            app.games
                .discovery
                .visible(app.game_links(), app.hidden_discoveries(), "", None),
            [1]
        );

        let mut restarted = App::workspace(&ctx);
        restarted.test_desktop(&dir);
        restarted.games.discovery.games = app.games.discovery.games.clone();
        assert_eq!(restarted.game_links(), &saved);
        assert_eq!(
            restarted.games.discovery.visible(
                restarted.game_links(),
                restarted.hidden_discoveries(),
                "",
                None
            ),
            [1]
        );

        let mut removed = saved;
        removed.get_mut("chosen.exe").unwrap().removed = true;
        assert!(restarted.save_game_links(removed.clone()));
        assert_eq!(restarted.game_links(), &removed);
        assert_eq!(
            restarted.games.discovery.visible(
                restarted.game_links(),
                restarted.hidden_discoveries(),
                "",
                None
            ),
            [1]
        );
        assert!(restarted.save_game_links(BTreeMap::from([("chosen.exe".into(), rule)])));
        assert_eq!(
            restarted.game_links()["chosen.exe"].devices[&1].label,
            "Game profile"
        );
    }

    #[test]
    fn hidden_game_survives_refresh_restart_and_can_be_restored_offline() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let first = game("First", 1, None);
        let second = game("Second", 2, None);
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        assert!(app.hide_discovered_game(&first));
        assert!(app.game_links().is_empty());
        let id = first.discovery_id();
        let mut restarted = App::workspace(&ctx);
        restarted.test_desktop(&dir);
        assert_eq!(restarted.hidden_discoveries()[&id].title, "First");
        assert!(restarted.games.discovery.games.is_empty());
        restarted.games.discovery.games = vec![first.clone(), second.clone()];
        assert_eq!(
            restarted.games.discovery.visible(
                restarted.game_links(),
                restarted.hidden_discoveries(),
                "",
                None
            ),
            [1]
        );
        // Restoration also works when the game is not installed or the scan failed.
        restarted.games.discovery.games.clear();
        assert!(restarted.restore_discovered_game(&id));
        let mut restored = App::workspace(&ctx);
        restored.test_desktop(&dir);
        assert!(restored.hidden_discoveries().is_empty());
        restored.games.discovery.games = vec![first, second];
        assert_eq!(
            restored.games.discovery.visible(
                restored.game_links(),
                restored.hidden_discoveries(),
                "",
                None
            ),
            [0, 1]
        );
        assert!(restored.game_links().is_empty());
    }

    #[test]
    fn permanently_deleted_saved_game_stays_hidden_even_offline() {
        let first = game("First", 1, None);
        let state = State::default();
        let rule = Game {
            title: "First".into(),
            discovery_id: Some(first.discovery_id()),
            ..Game::new_link()
        };
        let mut hidden = HiddenGames::new();
        state.remember_removed(&mut hidden, "game.exe", &rule);
        let state = State {
            games: vec![first, game("Second", 2, None)],
            ..Default::default()
        };
        assert_eq!(state.visible(&BTreeMap::new(), &hidden, "", None), [1]);
    }
}

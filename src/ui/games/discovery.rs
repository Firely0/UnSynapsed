//! Read-only storefront suggestions. No discovered item enters the saved Game
//! map, monitor, input permissions or profile rules before an explicit Save.
use super::*;
use crate::games::installed::{self, HiddenGame, HiddenGames, Identity, Install, Results};
use std::sync::mpsc::{self, Receiver, TryRecvError};

mod index;
pub(super) use index::Listings;

const REFRESH: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(super) struct State {
    pending: Option<Receiver<Listings>>,
    last: Option<Instant>,
    pub(super) games: Listings,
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
                let _ = tx.send(installed::discover_games().into());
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
                    if *self.games != *results {
                        self.art = Default::default();
                    }
                    self.games = results;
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
        if visible && self.last.is_none_or(|t| t.elapsed() >= REFRESH) {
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
            .available(saved, hidden)
            .filter(|&i| {
                let game = &self.games[i];
                store.is_none_or(|store| game.store == store)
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
            })
            .collect()
    }

    pub(super) fn source_for(&self, key: &str, rule: &Game) -> Option<&Install> {
        self.games.unique_match(key, rule).map(|i| &self.games[i])
    }

    pub(super) fn matching_discovery(&self, key: &str, rule: &Game) -> Option<String> {
        self.games
            .unique_match(key, rule)
            .map(|i| self.games.id(i).to_owned())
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
            .get_id(&id)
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
        self.games.draft.rule.category = Some(gallery::discovery_category(&game));
        self.games.draft.choose_install(ctx, game);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn listings(games: Vec<Install>) -> Listings {
        Results {
            games,
            ..Default::default()
        }
        .into()
    }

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
    fn full_gallery_uses_one_snapshot_and_rechecks_saved_targets() {
        let games = (0..2048)
            .map(|i| {
                game(
                    &format!("Game {i}"),
                    i + 1,
                    Some(&format!("Games/Shared/{i}.exe")),
                )
            })
            .collect();
        let state = State {
            games: listings(games),
            ..Default::default()
        };
        let mut saved = (0..512)
            .map(|i| {
                let name = format!("{i}.exe");
                let mut rule = Game {
                    removed: i % 2 == 0,
                    ..Game::new_link()
                };
                if i % 3 != 0 {
                    rule.program = Some(format!("Games/Shared/{name}").into());
                }
                if i % 3 == 2 {
                    rule.discovery_id = Some(state.games.id(i).into());
                }
                assert_eq!(state.source_for(&name, &rule), Some(&state.games[i]));
                (name, rule)
            })
            .collect();
        let hidden =
            HiddenGames::from([(state.games.id(513).into(), hidden_game(&state.games[513]))]);
        let remaining = state.visible(&saved, &hidden, "", None);
        assert_eq!(remaining.len(), 2048 - 512 - 1);
        assert_eq!(&remaining[..2], &[512, 514]);
        saved.remove("0.exe");
        assert_eq!(state.visible(&saved, &hidden, "Game 0", None), [0]);
        assert_eq!(state.visible(&saved, &hidden, "2048", None), [2047]);
    }

    #[test]
    fn ambiguous_folders_and_exact_copies_keep_independent_targets() {
        let state = State {
            games: listings(vec![
                game("Edition", 1, None),
                game("Edition", 2, None),
                game("Third", 3, Some("Games/Shared/third.exe")),
            ]),
            ..Default::default()
        };
        let mut rule = Game {
            title: "Edition".into(),
            program: Some("Games/Shared/custom.exe".into()),
            ..Game::new_link()
        };
        assert!(state.matching_discovery("custom.exe", &rule).is_none());
        rule.program = state.games[2].executable.clone();
        assert_eq!(state.source_for("third.exe", &rule), Some(&state.games[2]));
        rule.discovery_id = Some(state.games.id(1).to_owned());
        assert_eq!(state.source_for("third.exe", &rule), Some(&state.games[1]));
        let saved = BTreeMap::from([("third.exe".into(), rule)]);
        assert_eq!(state.visible(&saved, &HiddenGames::new(), "", None), [0]);
    }

    #[test]
    fn steam_tools_keep_their_category_when_opened_from_a_suggestion() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        app.edit_discovered_game(&ctx, game("Wallpaper", 431960, Some("Apps/tool.exe")));
        assert!(app.games.draft.rule.category == Some(Category::Program));
        assert!(app.game_links().is_empty());
    }

    #[test]
    fn exact_programs_and_removed_links_are_not_duplicated() {
        let state = State {
            games: listings(vec![
                game("First", 1, Some("Games/Shared/one.exe")),
                game("Second", 2, Some("Games/Shared/two.exe")),
            ]),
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
            games: listings(vec![game("First", 1, None), game("Second", 2, None)]),
            pending: Some(rx),
            store: Some("Other"),
            ..Default::default()
        };
        tx.send(
            Results {
                games: vec![game("Second", 2, None)],
                ..Default::default()
            }
            .into(),
        )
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
            games: listings(vec![game("First", 1, None), game("Second", 2, None)]),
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
            games: listings(vec![
                game("First", 1, Some("Games/Shared/launcher.exe")),
                game("Second", 2, Some("Games/Shared/other.exe")),
            ]),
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
        tx.send(
            Results {
                games: vec![install.clone(), game("Second", 2, None)],
                ..Default::default()
            }
            .into(),
        )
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
        restarted.games.discovery.games = listings(app.games.discovery.games.to_vec());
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
        restarted.games.discovery.games = listings(vec![first.clone(), second.clone()]);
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
        restarted.games.discovery.games = Listings::default();
        assert!(restarted.restore_discovered_game(&id));
        let mut restored = App::workspace(&ctx);
        restored.test_desktop(&dir);
        assert!(restored.hidden_discoveries().is_empty());
        restored.games.discovery.games = listings(vec![first, second]);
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
            games: listings(vec![first, game("Second", 2, None)]),
            ..Default::default()
        };
        assert_eq!(state.visible(&BTreeMap::new(), &hidden, "", None), [1]);
    }
}

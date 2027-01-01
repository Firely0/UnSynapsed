//! Scan is explicit and temporary. Selecting an installation opens the same
//! editor as choosing an executable manually, without saving a game link.
use super::*;
use crate::games::installed::{self, Identity, Install, PackageApp, Results};
use std::sync::mpsc::{self, Receiver, TryRecvError};

fn label(game: &Install, previous: Option<&PackageApp>) -> String {
    let detail = match &game.identity {
        Identity::Steam(id) => id.to_string(),
        Identity::Gog(id) if game.executable.is_none() => {
            format!("{id} · {}", tr("Choose a game executable."))
        }
        Identity::Gog(id) => id.to_string(),
        Identity::Riot(id) => (*id).into(),
        Identity::Windows(app) if game.executable.is_none() => {
            let id = app
                .aumid
                .split_once('!')
                .map_or(app.aumid.as_str(), |(_, id)| id);
            format!("{id} · {}", tr("Choose a game executable."))
        }
        Identity::Program if game.executable.is_none() => tr("Choose a game executable.").into(),
        Identity::Program | Identity::Windows(_) => game
            .executable
            .as_deref()
            .and_then(std::path::Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    };
    let text = format!("{}   ·   {}   ·   {detail}", game.title, game.store);
    if let (Some(old), Identity::Windows(app)) = (previous, &game.identity)
        && old.aumid == app.aumid
        && old.full_name != app.full_name
    {
        trf!("Different version · {0}", text)
    } else {
        text
    }
}

fn location(game: &Install) -> String {
    let path = game.executable.as_ref().unwrap_or(&game.folder).display();
    if let Identity::Windows(pkg) = &game.identity {
        format!("{}\n{}\n{path}", pkg.aumid, pkg.full_name)
    } else {
        path.to_string()
    }
}

#[derive(Default)]
pub(super) struct Search {
    pending: Option<Receiver<Results>>,
    results: Option<Results>,
    query: String,
    category: Option<Category>,
    failed: bool,
}

impl Search {
    pub(super) fn open(&self) -> bool {
        self.pending.is_some() || self.results.is_some() || self.failed
    }
    pub(super) fn begin(&mut self, ctx: &Context) {
        if self.pending.is_some() || unsynapsed_engine::TEST_SUPPORT {
            return;
        }
        self.failed = false;
        let (tx, rx) = mpsc::sync_channel(1);
        let ctx = ctx.clone();
        if std::thread::Builder::new()
            .name("add-games".into())
            .spawn(move || {
                let _ = tx.send(installed::discover_picker());
                ctx.request_repaint();
            })
            .is_ok()
        {
            self.pending = Some(rx);
        } else {
            self.failed = true;
        }
    }
    fn show(
        &mut self,
        ui: &mut Ui,
        previous: Option<&PackageApp>,
    ) -> std::result::Result<Option<Install>, String> {
        if self.failed {
            self.failed = false;
            return Err("Game scan stopped. Try again or browse for a program.".into());
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(results) => {
                    self.results = Some(results);
                    self.pending = None;
                }
                Err(TryRecvError::Empty) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("Looking for installed games…"));
                    });
                    return Ok(None);
                }
                Err(TryRecvError::Disconnected) => {
                    *self = Self::default();
                    return Err("Game scan stopped. Try again or browse for a program.".into());
                }
            }
        }
        let Some(results) = &mut self.results else {
            return Ok(None);
        };
        let mut picked = None;
        ui.separator();
        if results.windows_unavailable {
            caption(
                ui,
                tr("Windows apps unavailable. Browse or choose a running program."),
            );
        }
        if results.games.is_empty() {
            caption(
                ui,
                tr(
                    "No local installations found. Browse for a program or choose one that is running.",
                ),
            );
        } else {
            ui.horizontal_wrapped(|ui| {
                overline(ui, tr("INSTALLED GAMES"));
                ui.label(results.games.len().to_string());
            });
            ui.add(
                TextEdit::singleline(&mut self.query)
                    .hint_text(tr("Filter installations"))
                    .desired_width(f32::INFINITY),
            );
            let query = self.query.trim().to_lowercase();
            let mut rows = results
                .games
                .iter()
                .enumerate()
                .filter(|(_, g)| {
                    query.is_empty()
                        || label(g, previous).to_lowercase().contains(&query)
                        || location(g).to_lowercase().contains(&query)
                })
                .collect::<Vec<_>>();
            if let Some(old) = previous {
                rows.sort_by_key(|(_, g)| !matches!(&g.identity, Identity::Windows(app) if app.aumid == old.aumid));
            }
            if rows.is_empty() {
                caption(ui, tr("No games match this search."));
            }
            ScrollArea::vertical()
                .id_salt("game-scan")
                .max_height(150.)
                .show_rows(ui, 26., rows.len(), |ui, range| {
                    for i in range {
                        let (index, g) = rows[i];
                        let row = ui
                            .add_sized(
                                [ui.available_width(), 26.],
                                Button::selectable(false, label(g, previous)).truncate(),
                            )
                            .on_hover_text(location(g));
                        if row.clicked() {
                            picked = Some(index);
                        }
                    }
                });
            if results.truncated {
                caption(
                    ui,
                    tr("Showing the first 2,048 installations. Browse to choose another program."),
                );
            }
            caption(
                ui,
                tr("Pick an installation to review the program and cover before saving."),
            );
        }
        ui.separator();
        Ok(picked.map(|index| results.games.swap_remove(index)))
    }
}
impl Draft {
    pub(super) fn scan(&mut self, ctx: &Context) {
        self.files.close();
        self.error.clear();
        self.search.begin(ctx);
    }
    pub(super) fn installed(&mut self, ui: &mut Ui) {
        if let Some(app) = self.picked_package().map(|(_, app)| app).or_else(|| {
            self.rule.package.as_ref().filter(|_| {
                self.rule
                    .program
                    .as_deref()
                    .and_then(std::path::Path::to_str)
                    == Some(self.name.as_str())
            })
        }) {
            caption(ui, format!("Windows · {}\n{}", app.aumid, app.full_name));
        }
        let game = match self.search.show(ui, self.rule.package.as_ref()) {
            Ok(Some(game)) => game,
            Ok(None) => return,
            Err(e) => {
                self.error = e;
                return;
            }
        };
        self.choose_install(ui.ctx(), game);
    }

    pub(super) fn choose_install(&mut self, ctx: &Context, game: Install) {
        self.search = Default::default();
        self.package_pick = None;
        self.discovery_pick = Some(game.discovery_id());
        self.error.clear();
        if self.original.is_none() {
            if self.rule.category.is_none() {
                self.rule.category = Some(if installed::is_program(&game) {
                    Category::Program
                } else {
                    Category::Game
                });
            }
            self.rule.title = game.title;
            self.cover = Default::default();
            if let Some(art) = game.cover {
                self.cover.choose(ctx, art);
            } else if let Some(icon) = game.icon.or_else(|| {
                game.executable
                    .as_ref()
                    .filter(|p| {
                        cfg!(windows)
                            && p.extension()
                                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                    })
                    .cloned()
            }) && !unsynapsed_engine::TEST_SUPPORT
            {
                self.cover.choose_icon(ctx, icon);
            }
        }
        if let Some(exe) = game.executable {
            self.name = exe.display().to_string();
            if let Identity::Windows(package) = game.identity {
                self.package_pick = Some((exe, package));
            }
        } else {
            self.name.clear();
            self.files.programs_in(game.folder);
        }
    }

    pub(super) fn picked_package(&self) -> Option<&(std::path::PathBuf, PackageApp)> {
        self.package_pick
            .as_ref()
            .filter(|(file, _)| file.to_str() == Some(self.name.as_str()))
    }

    pub(super) fn bind_package(&self, item: &mut Game) -> bool {
        let Some((picked, package)) = self.picked_package() else {
            return true;
        };
        if !item.program.as_deref().is_some_and(|file| {
            crate::programs::same_path(file, picked) && package.identifies(file)
        }) {
            return false;
        }
        item.package = Some(package.clone());
        true
    }
}
// Saved and removed links keep their identity reserved. A manual name-only
// rule also reserves that basename, but different exact paths can coexist.
fn already_added(game: &Install, saved: &crate::games::Games) -> bool {
    let id = game.discovery_id();
    saved.iter().any(|(key, rule)| {
        rule.discovery_id.as_deref() == Some(id.as_str())
            || (rule.discovery_id.is_none()
                && game.store != "Applications"
                && rule.title(key).eq_ignore_ascii_case(&game.title)
                && rule.program.as_ref().is_some_and(|file| {
                    file.ancestors()
                        .skip(1)
                        .any(|p| crate::programs::same_path(p, &game.folder))
                }))
            || game.executable.as_ref().is_some_and(|file| {
                rule.program.as_ref().map_or_else(
                    || {
                        file.file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| name.eq_ignore_ascii_case(key))
                    },
                    |path| crate::programs::same_path(path, file),
                )
            })
    })
}

fn picker_category(game: &Install, results: &Results) -> Category {
    if installed::is_program(game) && !results.game_packages.contains(&game.discovery_id()) {
        Category::Program
    } else {
        Category::Game
    }
}

impl App {
    pub(super) fn open_add_game(&mut self, ctx: &Context) {
        self.edit_game(None);
        self.games.draft.add_picker = true;
        self.games.draft.search.begin(ctx);
    }

    pub(super) fn choose_picker_path(&mut self, path: std::path::PathBuf) {
        // Keep the existing editor's exact-target validation and approval
        // gate. Dropping or browsing must not save or activate a link.
        if !crate::ui::file_browser::local(&path) || !Kind::Program.accepts(&path) {
            self.games.draft.error = "Choose an application".into();
            return;
        }
        let draft = &mut self.games.draft;
        draft.name = path.display().to_string();
        draft.files.close();
        draft.search = Default::default();
        draft.add_picker = false;
        draft.error.clear();
    }

    pub(super) fn add_game_dialog(&mut self, ctx: &Context) {
        let saved = self.game_links().clone();
        let hidden = self.hidden_discoveries().clone();
        let artwork = &self.artwork;
        let cache = &mut self.games.discovery.art;
        let draft = &mut self.games.draft;
        let search = &mut draft.search;
        if let Some(rx) = &search.pending {
            match rx.try_recv() {
                Ok(results) => {
                    search.pending = None;
                    search.results = Some(results);
                }
                Err(TryRecvError::Empty) => (),
                Err(TryRecvError::Disconnected) => {
                    search.pending = None;
                    draft.error = "Game scan stopped. Try again or browse for a program.".into();
                }
            }
        }
        let mut picked = None;
        let mut path = None;
        let mut manual = false;
        let mut cancel = false;
        let modal = Modal::new(Id::new("add-games-programs")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 72.).clamp(280., 820.));
            heading(ui, tr("Add Games & Programs"));
            ui.horizontal_wrapped(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(28., 28.), Sense::hover());
                if search.pending.is_some() {
                    child(ui, r, "picker-progress").spinner();
                } else {
                    artwork.symbol(ui, "refresh", r.center(), 18.);
                    if hit(ui, r, "picker-refresh").on_hover_text(tr("Refresh")).clicked() {
                        search.begin(ctx);
                        draft.error.clear();
                    }
                }
                let (r, _) = ui.allocate_exact_size(vec2(26., 28.), Sense::hover());
                let center = r.center() - vec2(2., 2.);
                ui.painter().circle_stroke(center, 6., Stroke::new(1.5, SOFT));
                ui.painter().line_segment(
                    [center + vec2(4.2, 4.2), center + vec2(9., 9.)],
                    Stroke::new(1.5, SOFT),
                );
                let focus = hit(ui, r, "picker-search").on_hover_text(tr("Search")).clicked();
                let search_field = ui.add(TextEdit::singleline(&mut search.query)
                    .hint_text(tr("Search"))
                    .desired_width((ui.available_width() - 120.).clamp(80., 280.)));
                if focus {
                    search_field.request_focus();
                }
                ui.with_layout(Layout::right_to_left(Align::Center).with_main_wrap(true), |ui| {
                    if command(ui, tr("Browse…")).clicked() {
                        draft.files.toggle(Kind::Program, None);
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut search.category, None, tr("All"));
                ui.selectable_value(&mut search.category, Some(Category::Game), tr("Games"));
                ui.selectable_value(&mut search.category, Some(Category::Program), tr("Programs"));
                if search.pending.is_some() {
                    caption(ui, tr("Looking for installed games…"));
                }
            });
            if search.failed {
                caption(ui, tr("Game scan stopped. Try again or browse for a program."));
            }
            if let Some(results) = &search.results {
                let filter = search.query.trim().to_lowercase();
                let rows: Vec<_> = results.games.iter().filter(|game| {
                    let category = picker_category(game, results);
                    !hidden.contains_key(&game.discovery_id())
                        && !already_added(game, &saved)
                        && search.category.is_none_or(|c| c == category)
                        && (filter.is_empty() || game.title.to_lowercase().contains(&filter)
                            || location(game).to_lowercase().contains(&filter)
                            || game.store.to_lowercase().contains(&filter))
                }).collect();
                if results.windows_unavailable {
                    caption(ui, tr("Windows apps unavailable. Browse or choose a running program."));
                }
                if rows.is_empty() {
                    caption(ui, tr("No games match this search."));
                }
                ScrollArea::vertical().id_salt("add-games-rows")
                    .max_height((ctx.content_rect().height() - 300.).clamp(100., 440.))
                    .show_rows(ui, 50., rows.len(), |ui, range| {
                        for i in range {
                            let game = rows[i];
                            let (rect, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 50.), Sense::click());
                            ui.painter().rect_filled(rect, 4, if response.hovered() { PANEL } else { BG });
                            let icon = Rect::from_center_size(rect.left_center() + vec2(26., 0.), vec2(38., 38.));
                            let mut drawn = false;
                            let icon_path = game.icon.as_deref().or_else(|| {
                                game.executable.as_deref().filter(|p| cfg!(windows)
                                    && p.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
                            });
                            if let Some(file) = icon_path
                                && let Some(id) = cache.get(ctx, file, true)
                            {
                                ui.painter().image(
                                    id, icon, Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)), Color32::WHITE,
                                );
                                drawn = true;
                            }
                            if !drawn && !gallery::discovery_art(ui, icon, cache, Some(game), None) {
                                artwork.symbol(ui, if picker_category(game, results) == Category::Game {
                                    "games"
                                } else { "grid" }, icon.center(), 28.);
                            }
                            let labels = Rect::from_min_max(rect.min + vec2(52., 3.), rect.max - vec2(7., 4.));
                            let mut row = child(ui, labels, ("add-game-row", i));
                            row.set_max_width(labels.width());
                            row.spacing_mut().item_spacing.y = 2.;
                            row.add(Label::new(RichText::new(&game.title).color(if response.hovered() { GREEN } else { Color32::WHITE })).truncate());
                            row.add(Label::new(RichText::new(location(game)).size(12.).color(SOFT)).truncate());
                            if response.on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text(format!("{}\n{}", game.title, location(game))).clicked()
                                && search.pending.is_none()
                            {
                                picked = Some((game.clone(), picker_category(game, results)));
                            }
                        }
                    });
                if results.truncated {
                    caption(ui, tr("Showing the first 2,048 installations. Browse to choose another program."));
                }
            }
            caption(ui, tr("Pick an installation to review the program and cover before saving."));
            ui.separator();
            caption(ui, tr("Drop an application or enter its file name"));
            file_browser::path_field(ui, &mut draft.name, tr("Game or program"), ui.available_width());
            if small(ui, tr("Running programs")).clicked() {
                draft.files.toggle(Kind::Running, None);
            }
            if let Some(file) = draft.files.show(ui) {
                path = Some(file);
            }
            if !draft.error.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, notice(&draft.error));
            }
            ui.with_layout(Layout::right_to_left(Align::Center).with_main_wrap(true), |ui| {
                manual = ui.add_enabled(!draft.name.trim().is_empty(), Button::new(tr("Continue"))).clicked();
                cancel = command(ui, tr("Cancel")).clicked();
            });
        });
        if cancel || modal.should_close() {
            self.desk.games_open = false;
            self.games.draft = Default::default();
        } else if let Some((game, category)) = picked {
            // Recheck the live saved snapshot before turning a suggestion into
            // a draft. The normal Save path also validates duplicates.
            if !already_added(&game, self.game_links())
                && !self.hidden_discoveries().contains_key(&game.discovery_id())
            {
                let draft = &mut self.games.draft;
                draft.add_picker = false;
                draft.rule.category = Some(category);
                draft.choose_install(ctx, game);
            }
        } else if let Some(file) = path {
            self.choose_picker_path(file);
        } else if manual {
            let draft = &mut self.games.draft;
            draft.add_picker = false;
            draft.files.close();
            draft.search = Default::default();
            draft.error.clear();
        }
    }
}

impl App {
    pub(in crate::ui) fn scan_games(&mut self, ctx: &Context) {
        // A device-gallery refresh must never open the general editor.
        self.refresh_game_discovery(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_excludes_saved_and_removed_exact_targets_but_not_other_copies() {
        let game = Install {
            title: "Editor".into(),
            store: "Applications",
            identity: Identity::Program,
            folder: "Apps/Editor".into(),
            executable: Some("Apps/Editor/editor.exe".into()),
            cover: None,
            icon: None,
        };
        let mut saved = BTreeMap::from([(
            "editor.exe".into(),
            Game {
                program: game.executable.clone(),
                removed: true,
                ..Game::new_link()
            },
        )]);
        assert!(already_added(&game, &saved));
        saved.get_mut("editor.exe").unwrap().program = Some("Other/editor.exe".into());
        assert!(!already_added(&game, &saved));
        saved.get_mut("editor.exe").unwrap().program = None;
        assert!(already_added(&game, &saved));
        assert_eq!(
            picker_category(&game, &Results::default()),
            Category::Program
        );
    }

    #[test]
    fn opening_picker_and_selecting_a_path_does_not_save_or_link() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let rule = Game::new_link();
        let saved = BTreeMap::from([("other.exe".into(), rule)]);
        assert!(app.save_game_links(saved.clone()));
        app.open_add_game(&ctx);
        assert!(app.games.draft.add_picker);
        let file = dir.path().join("new.exe");
        app.choose_picker_path(file.clone());
        assert!(!app.games.draft.add_picker);
        assert_eq!(app.games.draft.name, file.display().to_string());
        assert_eq!(app.game_links(), &saved);
        assert!(app.games.draft.rule.local_approval.is_none());
    }

    #[test]
    fn a_shared_store_entry_explains_that_a_manual_pick_is_needed() {
        let candidate = Install {
            title: "Collection".into(),
            store: "Epic Games",
            identity: Identity::Program,
            folder: std::env::temp_dir(),
            executable: None,
            cover: None,
            icon: None,
        };
        assert!(label(&candidate, None).contains(tr("Choose a game executable.")));
    }

    #[test]
    fn a_packaged_update_is_only_a_suggestion_and_a_changed_file_needs_a_new_pick() {
        let previous = PackageApp {
            aumid: "Fixture.Collection_8abcdefgh1234!Game".into(),
            full_name: "Fixture.Collection_1.0.0.0_x64__8abcdefgh1234".into(),
        };
        let updated = PackageApp {
            full_name: previous.full_name.replace("1.0.0.0", "2.0.0.0"),
            ..previous.clone()
        };
        let base = std::env::temp_dir();
        let program = base.join(&previous.full_name).join("play.exe");
        let folder = base.join(&updated.full_name);
        let new_program = folder.join("play.exe");
        let mut candidate = Install {
            title: "Game".into(),
            store: "Windows",
            identity: Identity::Windows(updated.clone()),
            folder,
            executable: None,
            cover: None,
            icon: None,
        };
        assert!(label(&candidate, Some(&previous)).contains("Choose a game executable."));
        candidate.executable = Some(new_program.clone());
        assert!(label(&candidate, Some(&previous)).contains("Different version"));
        let mut other = previous.clone();
        other.aumid.push('B');
        assert!(!label(&candidate, Some(&other)).contains("Different version"));
        assert!(location(&candidate).contains(&updated.aumid));
        let mut draft = Draft {
            original: Some("play.exe".into()),
            name: program.display().to_string(),
            rule: Game {
                program: Some(program),
                package: Some(previous),
                local_approval: Some([13; 32]),
                ..Game::new_link()
            },
            ..Default::default()
        };
        let before = draft.rule.clone();
        let id = candidate.discovery_id();
        draft.choose_install(&Context::default(), candidate);
        assert_eq!(draft.rule, before);
        assert_eq!(draft.discovery_pick.as_deref(), Some(id.as_str()));
        assert_eq!(draft.name, new_program.display().to_string());
        let mut item = draft.rule.clone();
        assert!(!draft.bind_package(&mut item));
        item.program = Some(new_program);
        assert!(draft.bind_package(&mut item));
        assert_eq!(item.package, Some(updated));
        item.retain_approval(Some(&before));
        assert!(item.local_approval.is_none());
        draft.name = "other.exe".into();
        assert!(draft.picked_package().is_none());
    }
}

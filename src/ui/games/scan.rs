//! Scan is explicit and temporary. Selecting an installation opens the same
//! editor as choosing an executable manually, without saving a game link.
use super::*;
use crate::games::installed::{self, Identity, Install, PackageApp, Results};
use std::sync::mpsc::{self, Receiver, TryRecvError};

fn label(game: &Install, previous: Option<&PackageApp>) -> String {
    let detail = match &game.identity {
        Identity::Steam(id) => id.to_string(),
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
}

impl Search {
    pub(super) fn open(&self) -> bool {
        self.pending.is_some() || self.results.is_some()
    }
    pub(super) fn begin(&mut self, ctx: &Context) {
        if self.pending.is_some() {
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let ctx = ctx.clone();
        self.pending = Some(rx);
        self.results = None;
        self.query.clear();
        std::thread::spawn(move || {
            let _ = tx.send(installed::discover());
            ctx.request_repaint();
        });
    }
    fn show(
        &mut self,
        ui: &mut Ui,
        previous: Option<&PackageApp>,
    ) -> std::result::Result<Option<Install>, String> {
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

    fn choose_install(&mut self, ctx: &Context, game: Install) {
        self.search = Default::default();
        self.package_pick = None;
        self.error.clear();
        if self.original.is_none() {
            self.rule.title = game.title;
            self.cover = Default::default();
            if let Some(art) = game.cover {
                self.cover.choose(ctx, art);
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
impl App {
    pub(in crate::ui) fn scan_games(&mut self, ctx: &Context) {
        if !self.desk.games_open {
            self.edit_game(None);
        }
        self.games.draft.scan(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_store_entry_explains_that_a_manual_pick_is_needed() {
        let candidate = Install {
            title: "Collection".into(),
            store: "Epic Games",
            identity: Identity::Program,
            folder: std::env::temp_dir(),
            executable: None,
            cover: None,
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
        draft.choose_install(&Context::default(), candidate);
        assert_eq!(draft.rule, before);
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

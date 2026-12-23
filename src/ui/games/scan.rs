//! Scan is explicit and temporary. Selecting an installation opens the same
//! editor as choosing an executable manually, without saving a game link.
use super::*;
use crate::games::installed::{self, Install, Results};
use std::sync::mpsc::{self, Receiver, TryRecvError};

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
    fn show(&mut self, ui: &mut Ui) -> std::result::Result<Option<Install>, String> {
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
            let rows = results
                .games
                .iter()
                .enumerate()
                .filter(|(_, g)| {
                    query.is_empty()
                        || g.title.to_lowercase().contains(&query)
                        || g.store.to_lowercase().contains(&query)
                        || g.executable.as_ref().is_some_and(|p| {
                            p.file_name().is_some_and(|n| {
                                n.to_string_lossy().to_lowercase().contains(&query)
                            })
                        })
                })
                .collect::<Vec<_>>();
            if rows.is_empty() {
                caption(ui, tr("No games match this search."));
            }
            ScrollArea::vertical()
                .id_salt("game-scan")
                .max_height(150.)
                .show_rows(ui, 26., rows.len(), |ui, range| {
                    for i in range {
                        let (index, g) = rows[i];
                        let label = format!("{}   ·   {}", g.title, g.store);
                        let row = ui
                            .add_sized(
                                [ui.available_width(), 26.],
                                Button::selectable(false, label).truncate(),
                            )
                            .on_hover_text(
                                g.executable
                                    .as_ref()
                                    .unwrap_or(&g.folder)
                                    .display()
                                    .to_string(),
                            );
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
        let game = match self.search.show(ui) {
            Ok(Some(game)) => game,
            Ok(None) => return,
            Err(e) => {
                self.error = e;
                return;
            }
        };
        self.search = Default::default();
        self.error.clear();
        if self.original.is_none() {
            self.rule.title = game.title;
            self.cover = Default::default();
            if let Some(art) = game.cover {
                self.cover.choose(ui.ctx(), art);
            }
        }
        if let Some(exe) = game.executable {
            self.name = exe.display().to_string();
        } else {
            self.name.clear();
            self.files.programs_in(game.folder);
        }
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

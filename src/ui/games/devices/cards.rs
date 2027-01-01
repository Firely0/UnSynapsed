//! Per-device gallery. A browser is tied to a single arrival. A pending
//! installation also owns the exact link selected before opening its picker.
use super::super::availability::Availability;
use super::*;
use gallery::{LinkMark, Order, View};

pub(in crate::ui::games) struct BrowserState {
    model: u16,
    source: Source,
    profile: Option<String>,
    initialized: bool,
    view: View,
    order: Order,
    query: String,
    pick: Option<ProfilePick>,
}

#[derive(Clone)]
enum Tile {
    Saved(String),
    Detected(usize),
}

enum Action {
    Select(Tile),
    Edit(Tile),
    Save,
    Cancel,
    Close,
}

impl BrowserState {
    fn preference(model: u16) -> String {
        format!("linked_device_gallery_{model:04x}")
    }

    pub(super) fn open(app: &App, model: u16, source: Source) -> Self {
        let profile = app
            .games
            .profile
            .as_ref()
            .filter(|f| f.model == model && f.source == source)
            .map(|f| f.name.clone());
        let (view, order) = app
            .game_gallery_preference(&Self::preference(model))
            .map(|(v, o)| (View::from_label(&v), Order::from_label(&o)))
            .unwrap_or_default();
        Self {
            model,
            source,
            profile,
            initialized: false,
            view: if View::DEVICE.contains(&view) {
                view
            } else {
                View::All
            },
            order,
            query: String::new(),
            pick: None,
        }
    }

    pub(super) fn matches(&self, model: u16, source: Source) -> bool {
        self.model == model && self.source == source
    }

    fn filter(&self) -> Option<Filter> {
        self.profile.as_ref().map(|name| Filter {
            model: self.model,
            source: self.source,
            name: name.clone(),
        })
    }

    fn names(&self, app: &App) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        for mouse in [false, true] {
            names.extend(
                app.linkable_keys(mouse)
                    .into_iter()
                    .filter(|k| k.model == self.model)
                    .map(|k| k.profile),
            );
        }
        names.extend(
            app.game_choices()
                .into_iter()
                .filter(|c| {
                    c.model == self.model && c.pid == self.source.endpoint && !c.name.is_empty()
                })
                .map(|c| c.name),
        );
        for choice in lighting::choices(app, &Game::new_link()) {
            if choice.target == Output::model(self.model) {
                names.extend(choice.profiles);
            }
        }
        names
    }

    pub(super) fn show(&mut self, app: &mut App, ctx: &Context) -> bool {
        let previous = (self.view, self.order);
        let modal = Modal::new(Id::new(("linked-device-gallery", self.model, self.source))).show(
            ctx,
            |ui| {
                ui.set_width((ctx.content_rect().width() - 72.).clamp(280., 1100.));
                heading(
                    ui,
                    &format!("{} · {}", tr("Linked Games"), device_name(self.model)),
                );
                if let Some(pick) = &mut self.pick {
                    return pick.review(ui, app);
                }
                self.filters(ui, app);
                let filter = self.filter();
                let writable = filter.as_ref().is_some_and(|f| app.source_current(f));
                let options = filter
                    .as_ref()
                    .filter(|_| writable)
                    .map(|f| app.additions(f))
                    .unwrap_or_default();
                if !self.source.confirmed() {
                    caption(
                        ui,
                        tr("The selected device changed. Refresh the device list."),
                    );
                }
                let action = self.grid(ui, app, &options, writable);
                if command(ui, tr("Close")).clicked() {
                    Some(Action::Close)
                } else {
                    action
                }
            },
        );
        if previous != (self.view, self.order) {
            app.save_game_gallery_preference(
                &Self::preference(self.model),
                self.view.label(),
                self.order.label(),
            );
        }
        if modal.should_close() {
            return self.pick.take().is_some();
        }
        match modal.inner {
            Some(Action::Close) => return false,
            Some(Action::Cancel) => self.pick = None,
            Some(Action::Save) => {
                if let Some(pending) = &mut self.pick {
                    match app.save_discovered_profile(pending) {
                        Ok(()) => self.pick = None,
                        Err(error) => pending.error = error,
                    }
                }
            }
            Some(Action::Select(tile)) => {
                if let Some(filter) = self.filter()
                    && app.source_current(&filter)
                {
                    match tile {
                        Tile::Saved(id) => {
                            if !app.save_profile_toggle(&filter, &id) && app.msg.is_empty() {
                                app.info("This suggestion changed. Open it again.");
                            }
                        }
                        Tile::Detected(index) => {
                            if let Some(part) = app.additions(&filter).into_iter().next() {
                                self.pick = Some(ProfilePick::new(
                                    ctx,
                                    filter,
                                    part,
                                    app.games.discovery.games[index].clone(),
                                ));
                            }
                        }
                    }
                }
            }
            Some(Action::Edit(tile)) => {
                match tile {
                    Tile::Saved(id) => app.edit_game(Some(id)),
                    Tile::Detected(index) => {
                        app.edit_discovered_game(ctx, app.games.discovery.games[index].clone())
                    }
                }
                return false;
            }
            None => {}
        }
        true
    }

    fn filters(&mut self, ui: &mut Ui, app: &mut App) {
        let names = self.names(app);
        if !self.initialized {
            self.profile = self
                .profile
                .take()
                .or_else(|| {
                    let selected = match self.model {
                        WIRED => app.library.selected.get(&Target::Mouse),
                        DOCK => app.library.selected.get(&Target::Dock),
                        model => app.library.products.get(&model).map(|set| &set.selected),
                    };
                    selected.filter(|name| names.contains(*name)).cloned()
                })
                .or_else(|| names.first().cloned());
            self.initialized = true;
        }
        if self.profile.as_ref().is_some_and(|n| !names.contains(n)) {
            // Never silently switch the target of the next click after a refresh.
            self.profile = None;
            caption(ui, tr("This suggestion changed. Open it again."));
        }
        let view_width = View::width(ui, &View::DEVICE);
        let order_width = Order::width(ui);
        ui.horizontal_wrapped(|ui| {
            ComboBox::from_id_salt("device-profile-choice")
                .width(200_f32.min(ui.available_width().max(1.)))
                .truncate()
                .selected_text(self.profile.as_deref().unwrap_or(tr("Linked profiles")))
                .show_ui(ui, |ui| {
                    for name in names {
                        ui.selectable_value(&mut self.profile, Some(name.clone()), name);
                    }
                });
            ui.label(tr("Views"));
            ComboBox::from_id_salt("device-game-view")
                .width(view_width.min(ui.max_rect().width()))
                .truncate()
                .selected_text(tr(self.view.label()))
                .show_ui(ui, |ui| {
                    for view in View::DEVICE {
                        ui.selectable_value(&mut self.view, view, tr(view.label()));
                    }
                });
            ui.label(tr("Order"));
            ComboBox::from_id_salt("device-game-order")
                .width(order_width.min(ui.max_rect().width()))
                .truncate()
                .selected_text(tr(self.order.label()))
                .show_ui(ui, |ui| {
                    for value in [
                        Order::Ascending,
                        Order::Descending,
                        Order::Recent,
                        Order::Most,
                    ] {
                        ui.selectable_value(&mut self.order, value, tr(value.label()));
                    }
                });
        });
        ui.horizontal(|ui| {
            let (r, response) = ui.allocate_exact_size(vec2(30., 27.), Sense::click());
            if app.games.discovery.scanning() {
                child(ui, r, "device-gallery-spinner").spinner();
            } else {
                app.artwork.symbol(ui, "refresh", r.center(), 18.);
                if response
                    .on_hover_text(tr("Refresh installed games"))
                    .clicked()
                {
                    app.refresh_game_discovery(ui.ctx());
                }
            }
            ui.add(
                TextEdit::singleline(&mut self.query)
                    .hint_text(tr("Search"))
                    .desired_width(ui.available_width().clamp(80., 260.)),
            );
        });
    }

    fn tiles(&self, app: &App) -> Vec<Tile> {
        let links = app.game_links();
        let view = if self.view == View::Removed {
            View::Removed
        } else {
            View::All
        };
        let mut tiles: Vec<_> = app
            .games
            .tiles_in(view, links, "", &self.query)
            .into_iter()
            .filter(|id| {
                let game = &links[id];
                let linked = self.profile.as_ref().map_or_else(
                    || linked_model(game, self.model),
                    |name| {
                        profile_state(game, &app.library, self.model, name) == ProfileLink::Selected
                    },
                );
                match self.view {
                    View::Linked => linked,
                    View::Unlinked => !linked,
                    _ => true,
                }
            })
            .map(Tile::Saved)
            .collect();
        if matches!(self.view, View::All | View::Unlinked) {
            tiles.extend(
                app.games
                    .discovery
                    .visible(links, app.hidden_discoveries(), &self.query, None)
                    .into_iter()
                    .map(Tile::Detected),
            );
        }
        tiles.sort_by_cached_key(|tile| match tile {
            Tile::Saved(id) => links[id].title(id).to_lowercase(),
            Tile::Detected(i) => app.games.discovery.games[*i].title.to_lowercase(),
        });
        match self.order {
            Order::Ascending => (),
            Order::Descending => tiles.reverse(),
            Order::Recent | Order::Most => tiles.sort_by_key(|tile| {
                let stat = match tile {
                    Tile::Saved(id) => app.games.monitor.stats.get(id),
                    Tile::Detected(_) => None,
                };
                std::cmp::Reverse(stat.map_or(0, |stat| {
                    if self.order == Order::Recent {
                        stat.0
                    } else {
                        stat.1
                    }
                }))
            }),
        }
        tiles
    }

    fn grid(&self, ui: &mut Ui, app: &mut App, options: &[Part], writable: bool) -> Option<Action> {
        let tiles = self.tiles(app);
        if tiles.is_empty() {
            caption(ui, tr("No matching games."));
            return None;
        }
        let gap = 12.;
        let available = (ui.available_width() - ui.spacing().scroll.allocated_width()).max(1.);
        let columns = ((available / 210.).floor() as usize).clamp(1, 5);
        let width = ((available - gap * (columns - 1) as f32) / columns as f32).max(1.);
        let title_height = ui
            .painter()
            .layout_no_wrap("Ag".into(), FontId::proportional(14.), INK)
            .size()
            .y;
        let status_height = ui.text_style_height(&TextStyle::Body);
        let height = profile_tile_height(
            (width - 10.).max(1.) / 1.91,
            title_height,
            status_height,
            ui.spacing().item_spacing.y,
        );
        let max_height = (ui.ctx().content_rect().height() - 245.).clamp(100., 520.);
        let mut action = None;
        ScrollArea::vertical()
            .id_salt("device-gallery-games")
            .max_height(max_height)
            .auto_shrink([false, true])
            .show_rows(ui, height, tiles.len().div_ceil(columns), |ui, range| {
                for row in range {
                    let first = row * columns;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for tile in &tiles[first..(first + columns).min(tiles.len())] {
                            let (b, _) =
                                ui.allocate_exact_size(vec2(width, height), Sense::hover());
                            if ui.is_rect_visible(b)
                                && let Some(edit) = self.tile(ui, app, b, tile, options, writable)
                            {
                                action = Some(edit);
                            }
                        }
                    });
                }
            });
        action
    }

    fn tile(
        &self,
        ui: &mut Ui,
        app: &mut App,
        bounds: Rect,
        tile: &Tile,
        options: &[Part],
        writable: bool,
    ) -> Option<Action> {
        let picture = Rect::from_min_size(
            bounds.min + vec2(5., 5.),
            vec2(
                (bounds.width() - 10.).max(1.),
                (bounds.width() - 10.).max(1.) / 1.91,
            ),
        );
        ui.painter().rect_filled(bounds, 4, PANEL);
        let (id, game, install) = match tile {
            Tile::Saved(key) => (
                key.as_str(),
                Some(app.game_links()[key].clone()),
                app.games
                    .discovery
                    .source_for(key, &app.game_links()[key])
                    .cloned(),
            ),
            Tile::Detected(i) => (
                app.games.discovery.games.id(*i),
                None,
                Some(app.games.discovery.games[*i].clone()),
            ),
        };
        let identity = Id::new((
            self.model,
            self.source,
            &self.profile,
            game.is_some(),
            id,
            install.as_ref().map(|g| &g.executable),
        ));
        let (title, path) = if let Some(game) = &game {
            (game.title(id), game.executable(id))
        } else {
            let install = install.as_ref()?;
            (
                install.title.as_str(),
                install
                    .executable
                    .as_ref()
                    .unwrap_or(&install.folder)
                    .display()
                    .to_string(),
            )
        };
        let availability = game
            .as_ref()
            .map_or(Availability::Present, |g| app.games.availability.status(g));
        let linked = game.as_ref().is_some_and(|g| linked_model(g, self.model));
        let removed = game.as_ref().is_some_and(|g| g.removed);
        let missing = availability == Availability::Missing;
        let state = game
            .as_ref()
            .zip(self.profile.as_ref())
            .map_or(ProfileLink::None, |(g, name)| {
                profile_state(g, &app.library, self.model, name)
            });
        if let Some(texture) = game
            .as_ref()
            .and_then(|g| g.cover)
            .and_then(|key| app.games.covers.get(ui.ctx(), key))
        {
            ui.painter().image(
                texture,
                picture,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        } else if !gallery::discovery_art(
            ui,
            picture,
            &mut app.games.discovery.art,
            install.as_ref(),
            game.as_ref().and_then(|g| g.program.as_deref()),
        ) {
            app.artwork.symbol(ui, "games", picture.center(), 48.);
        }
        if missing || removed {
            ui.painter()
                .rect_filled(picture, 3, Color32::from_black_alpha(165));
        }
        if linked && !missing {
            border(ui, bounds, 4, GREEN);
        }
        let filter = self.filter();
        let enabled = writable
            && !removed
            && if let Some(rule) = &game {
                let mut trial = rule.clone();
                (state == ProfileLink::Selected || !missing)
                    && filter
                        .as_ref()
                        .is_some_and(|f| toggle_profile(&mut trial, &app.library, f, options))
                    && (trial.program.is_some() || trial.local_inputs().next().is_none())
            } else {
                !options.is_empty()
            };
        let mark = match state {
            ProfileLink::None => LinkMark::Empty,
            ProfileLink::Selected => LinkMark::Checked,
            ProfileLink::Other(_) => LinkMark::Mixed,
        };
        let hint = if !enabled && game.as_ref().is_some_and(|g| g.program.is_none()) {
            tr("Choose the program file before linking a local input profile.").to_owned()
        } else {
            profile_status(title, &ProfileLink::Selected, self.profile.as_deref())
        };
        let select = Rect::from_min_size(picture.min + vec2(4., 4.), vec2(27., 27.));
        let edit = hit(ui, picture, ("device-game-details", identity))
            .on_hover_text(path)
            .clicked();
        let click = gallery::link_mark(
            ui,
            select,
            ("profile-checkbox", identity),
            mark,
            enabled,
            &hint,
        );
        let status = if removed {
            tr("Paused")
        } else if missing {
            tr("Unavailable")
        } else if linked {
            tr("Linked")
        } else {
            tr(availability.label())
        };
        let status = profile_status(status, &state, self.profile.as_deref());
        let mut footer = child(
            ui,
            Rect::from_min_max(
                pos2(bounds.left() + 8., picture.bottom() + 5.),
                bounds.max - vec2(8., 4.),
            ),
            ("device-game-footer", identity),
        );
        footer.vertical_centered(|ui| {
            ui.add(Label::new(RichText::new(title).size(14.)).truncate())
                .on_hover_text(title);
            ui.add(
                Label::new(RichText::new(&status).color(if linked && !missing {
                    GREEN
                } else {
                    SOFT
                }))
                .truncate(),
            )
            .on_hover_text(status);
        });
        if click {
            Some(Action::Select(tile.clone()))
        } else if edit
            && !ui
                .ctx()
                .pointer_hover_pos()
                .is_some_and(|p| select.contains(p))
        {
            Some(Action::Edit(tile.clone()))
        } else {
            None
        }
    }
}

impl ProfilePick {
    fn review(&mut self, ui: &mut Ui, app: &App) -> Option<Action> {
        if let Err(error) = self.cover.poll(ui.ctx()) {
            self.error = error.to_string();
        }
        let mut action = None;
        ScrollArea::vertical()
            .id_salt("review-discovered-profile")
            .max_height((ui.ctx().content_rect().height() - 180.).max(100.))
            .show(ui, |ui| {
                heading(ui, &self.install.title);
                caption(ui, self.part.label(&Game::new_link(), &app.library));
                file_browser::path_field(
                    ui,
                    &mut self.path,
                    tr("Choose a game executable."),
                    ui.available_width(),
                );
                if small(ui, tr("Browse…")).clicked() {
                    self.files.toggle(Kind::Program, Some(&self.install.folder));
                }
                if let Some(path) = self.files.show(ui) {
                    self.path = path.display().to_string();
                    self.error.clear();
                }
                if !self.error.is_empty() {
                    ui.colored_label(Color32::LIGHT_RED, notice(&self.error));
                }
            });
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !self.cover.pending() && !self.path.trim().is_empty(),
                    Button::new(tr("Save")),
                )
                .clicked()
            {
                action = Some(Action::Save);
            }
            if command(ui, tr("Cancel")).clicked() {
                action = Some(Action::Cancel);
            }
        });
        action
    }
}

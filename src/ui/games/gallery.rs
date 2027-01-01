//! Game tiles and the filters shared by the game and device views.
use super::availability::Availability;
use super::*;
use std::cmp::Reverse;

#[derive(Copy, Clone, Default, PartialEq, Eq)]
pub(super) enum View {
    #[default]
    All,
    Games,
    Programs,
    Unavailable,
    Linked,
    Unlinked,
    Discovered,
    Removed,
}
#[derive(Copy, Clone, Default, PartialEq, Eq)]
pub(super) enum Order {
    #[default]
    Ascending,
    Descending,
    Recent,
    Most,
}

impl View {
    const ALL: [Self; 8] = [
        Self::All,
        Self::Games,
        Self::Programs,
        Self::Unavailable,
        Self::Linked,
        Self::Unlinked,
        Self::Discovered,
        Self::Removed,
    ];
    pub(super) const DEVICE: [Self; 4] = [Self::All, Self::Linked, Self::Unlinked, Self::Removed];

    pub(super) fn width(ui: &Ui, choices: &[Self]) -> f32 {
        choices
            .iter()
            .map(|v| label_width(ui, v.label()) + 32.)
            .fold(150., f32::max)
    }

    pub(super) fn from_label(label: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|v| v.label() == label)
            .unwrap_or_default()
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::All => "All games and programs",
            Self::Games => "Games",
            Self::Programs => "Programs",
            Self::Unavailable => "Unavailable",
            Self::Linked => "Linked games",
            Self::Unlinked => "Unlinked games",
            Self::Discovered => "Discovered games",
            Self::Removed => "Removed games",
        }
    }
    fn matches(self, g: &Game, category: Category, availability: Availability) -> bool {
        match self {
            Self::All => !g.removed,
            Self::Games => !g.removed && category == Category::Game,
            Self::Programs => !g.removed && category == Category::Program,
            Self::Unavailable => !g.removed && availability == Availability::Missing,
            Self::Linked => g.linked(),
            Self::Unlinked => !g.removed && !g.linked(),
            Self::Discovered => false,
            Self::Removed => g.removed,
        }
    }
}
fn label_width(ui: &Ui, label: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(
            tr(label).to_owned(),
            TextStyle::Body.resolve(ui.style()),
            INK,
        )
        .size()
        .x
}

impl Order {
    pub(super) fn width(ui: &Ui) -> f32 {
        [Self::Ascending, Self::Descending, Self::Recent, Self::Most]
            .into_iter()
            .map(|order| label_width(ui, order.label()) + 32.)
            .fold(150., f32::max)
    }

    pub(super) fn from_label(label: &str) -> Self {
        [Self::Ascending, Self::Descending, Self::Recent, Self::Most]
            .into_iter()
            .find(|v| v.label() == label)
            .unwrap_or_default()
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Ascending => "Name (A - Z)",
            Self::Descending => "Name (Z - A)",
            Self::Recent => "Last played",
            Self::Most => "Most played",
        }
    }
}
impl State {
    pub(super) fn category(&self, key: &str, game: &Game) -> Category {
        game.category.unwrap_or_else(|| {
            if let Some(source) = self.discovery.source_for(key, game) {
                return discovery_category(source);
            }
            if game.discovery_id.is_some() && game.package.is_none() {
                Category::Game
            } else {
                Category::Program
            }
        })
    }

    fn tiles(&self, games: &crate::games::Games, extra: &str, filter: &str) -> Vec<String> {
        self.tiles_in(self.view, games, extra, filter)
    }
    pub(super) fn tiles_in(
        &self,
        view: View,
        games: &crate::games::Games,
        extra: &str,
        filter: &str,
    ) -> Vec<String> {
        let filter = filter.trim().to_lowercase();
        let mut names = games
            .iter()
            .filter(|(n, g)| {
                let category = if matches!(view, View::Games | View::Programs) {
                    self.category(n, g)
                } else {
                    Category::Program
                };
                view.matches(g, category, self.availability.status(g))
                    && (n.to_lowercase().contains(&filter)
                        || g.title.to_lowercase().contains(&filter))
            })
            .map(|(n, _)| n.clone())
            .collect::<Vec<_>>();
        if matches!(view, View::All | View::Programs) {
            for name in extra.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if name.to_lowercase().contains(&filter)
                    && !games
                        .keys()
                        .chain(names.iter())
                        .any(|n| n.eq_ignore_ascii_case(name))
                {
                    names.push(name.into());
                }
            }
        }
        names.sort_by_cached_key(|n| {
            games
                .get(n)
                .map_or(n.as_str(), |g| g.title(n))
                .to_lowercase()
        });
        match self.order {
            Order::Ascending => (),
            Order::Descending => names.reverse(),
            Order::Recent => {
                names.sort_by_key(|n| Reverse(self.monitor.stats.get(n).map_or(0, |s| s.0)))
            }
            Order::Most => {
                names.sort_by_key(|n| Reverse(self.monitor.stats.get(n).map_or(0, |s| s.1)))
            }
        }
        names
    }
}

pub(super) fn discovery_category(game: &crate::games::installed::Install) -> Category {
    use crate::games::installed::Identity;
    if matches!(&game.identity, Identity::Steam(431960 | 227260 | 993090)) {
        Category::Program
    } else {
        Category::Game
    }
}

enum Tile {
    Saved(String),
    Detected(usize),
    Hidden(String),
}

impl App {
    pub(in crate::ui) fn refresh_game_discovery(&mut self, ctx: &Context) {
        self.games.availability.refresh();
        self.games.discovery.art = Default::default();
        self.games.discovery.refresh(ctx);
        ctx.request_repaint();
    }

    pub(in crate::ui) fn game_gallery_menus(&mut self, ui: &mut Ui) {
        if self.page == Screen::Games && self.desk.game_toolbar_in_header {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            self.game_gallery_actions(ui);
            // A wrapping row's available_width includes already used space.
            // Leave the two filters together, even when Search is expanded.
            let remaining = ui.available_size_before_wrap().x - self.game_gallery_filter_width(ui);
            if remaining < 0. {
                ui.end_row();
            } else {
                ui.add_space(remaining);
            }
            self.game_gallery_filters(ui);
        });
        ui.separator();
    }

    pub(in crate::ui) fn game_gallery_actions(&mut self, ui: &mut Ui) {
        let linked_devices = self.page == Screen::LinkedDevices;
        let search_id = Id::new("linked-games-search-open");
        let mut search_open = ui
            .data(|d| d.get_temp::<bool>(search_id))
            .unwrap_or_default()
            || !self.desk.game_filter.is_empty();
        let (bounds, response) = ui.allocate_exact_size(vec2(32., 30.), Sense::click());
        if response.hovered() {
            ui.painter().rect_filled(bounds, 4, PANEL);
        }
        let c = bounds.center();
        for offset in [vec2(9., 0.), vec2(0., 9.)] {
            ui.painter()
                .line_segment([c - offset, c + offset], Stroke::new(1.5, INK));
        }
        if response.on_hover_text(tr("Add game or program")).clicked() {
            self.open_add_game(ui.ctx());
        }
        let (bounds, response) = ui.allocate_exact_size(vec2(32., 30.), Sense::click());
        if response.hovered() {
            ui.painter().rect_filled(bounds, 4, PANEL);
        }
        if !linked_devices && self.games.discovery.scanning() {
            child(ui, bounds, "gallery-scan-spinner").spinner();
        } else {
            self.artwork.symbol(ui, "refresh", bounds.center(), 18.);
            if response
                .on_hover_text(tr(if linked_devices {
                    "Scan for installed games"
                } else {
                    "Refresh installed games"
                }))
                .clicked()
            {
                if linked_devices {
                    self.scan_games(ui.ctx());
                } else {
                    self.refresh_game_discovery(ui.ctx());
                }
            }
        }
        let (r, response) = ui.allocate_exact_size(vec2(32., 30.), Sense::click());
        if response.hovered() || search_open {
            ui.painter().rect_filled(r, 4, PANEL);
        }
        let center = r.center() - vec2(2., 2.);
        ui.painter()
            .circle_stroke(center, 6., Stroke::new(1.5, SOFT));
        ui.painter().line_segment(
            [center + vec2(4.2, 4.2), center + vec2(9., 9.)],
            Stroke::new(1.5, SOFT),
        );
        let toggled = response.on_hover_text(tr("Search")).clicked();
        if toggled {
            search_open = !search_open;
            if !search_open {
                self.desk.game_filter.clear();
            }
        }
        if search_open {
            let field = ui.add(
                TextEdit::singleline(&mut self.desk.game_filter)
                    .hint_text(tr("Search"))
                    .desired_width(130.),
            );
            if toggled {
                field.request_focus();
            }
            if field.has_focus() && ui.input(|i| i.key_pressed(eframe::egui::Key::Escape)) {
                search_open = false;
                self.desk.game_filter.clear();
            }
        }
        ui.data_mut(|d| d.insert_temp(search_id, search_open));
    }

    pub(in crate::ui) fn game_gallery_filter_width(&self, ui: &Ui) -> f32 {
        let order = label_width(ui, "Order") + Order::width(ui) + 24.;
        if self.page == Screen::LinkedDevices {
            order
        } else {
            order + label_width(ui, "Views") + View::width(ui, &View::ALL) + 24.
        }
    }

    pub(in crate::ui) fn game_gallery_filters(&mut self, ui: &mut Ui) {
        let linked_devices = self.page == Screen::LinkedDevices;
        if !self.games.gallery_loaded {
            if let Some((view, order)) = self.game_gallery_preference("linked_games_gallery") {
                self.games.view = View::from_label(&view);
                self.games.order = Order::from_label(&order);
            }
            self.games.gallery_loaded = true;
        }
        let previous = (self.games.view, self.games.order);

        if !linked_devices {
            ui.label(tr("Views"));
            ComboBox::from_id_salt("game-views")
                .width(View::width(ui, &View::ALL).min(ui.available_width().max(1.)))
                .truncate()
                .selected_text(tr(self.games.view.label()))
                .show_ui(ui, |ui| {
                    for view in View::ALL {
                        ui.selectable_value(&mut self.games.view, view, tr(view.label()));
                    }
                });
        }
        ui.label(tr("Order"));
        ComboBox::from_id_salt("game-order")
            .width(Order::width(ui))
            .truncate()
            .selected_text(tr(self.games.order.label()))
            .show_ui(ui, |ui| {
                for order in [
                    Order::Ascending,
                    Order::Descending,
                    Order::Recent,
                    Order::Most,
                ] {
                    let response =
                        ui.selectable_value(&mut self.games.order, order, tr(order.label()));
                    if matches!(order, Order::Recent | Order::Most) {
                        response.on_hover_text(tr("Only this session. No play history is saved."));
                    }
                }
            });
        if previous != (self.games.view, self.games.order) {
            self.save_game_gallery_preference(
                "linked_games_gallery",
                self.games.view.label(),
                self.games.order.label(),
            );
        }
    }

    pub(in crate::ui) fn games(&mut self, ui: &mut Ui) {
        self.game_gallery_menus(ui);
        self.game_key_status(ui);
        self.imported_game_choices(ui);
        let include_discovered = matches!(
            self.games.view,
            View::All | View::Games | View::Programs | View::Unlinked | View::Discovered
        );
        if include_discovered {
            self.discovery_toolbar(ui);
        }
        let mut tiles = self
            .games
            .tiles(self.game_links(), &self.p.games, &self.desk.game_filter)
            .into_iter()
            .map(Tile::Saved)
            .collect::<Vec<_>>();
        if include_discovered {
            let detected = self.games.discovery.visible(
                self.game_links(),
                self.hidden_discoveries(),
                &self.desk.game_filter,
                if self.games.view == View::Discovered {
                    self.games.discovery.store
                } else {
                    None
                },
            );
            tiles.extend(
                detected
                    .into_iter()
                    .filter(|&index| {
                        let category = discovery_category(&self.games.discovery.games[index]);
                        match self.games.view {
                            View::Games => category == Category::Game,
                            View::Programs => category == Category::Program,
                            _ => true,
                        }
                    })
                    .map(Tile::Detected),
            );
        }
        if self.games.view == View::Removed {
            let filter = self.desk.game_filter.trim().to_lowercase();
            let hidden = self
                .hidden_discoveries()
                .iter()
                .filter(|(_, game)| {
                    game.title.to_lowercase().contains(&filter)
                        || game.store.to_lowercase().contains(&filter)
                })
                .map(|(id, _)| Tile::Hidden(id.clone()));
            tiles.extend(hidden);
        }
        // Session statistics belong only to explicitly saved links.
        // Keep discoveries and hidden suggestions after saved links for
        // time-based orders; alphabetic orders combine both sources.
        if (include_discovered || self.games.view == View::Removed)
            && matches!(self.games.order, Order::Ascending | Order::Descending)
        {
            tiles.sort_by_cached_key(|tile| {
                let name = match tile {
                    Tile::Saved(name) => self
                        .game_links()
                        .get(name)
                        .map_or(name.as_str(), |g| g.title(name)),
                    Tile::Detected(index) => &self.games.discovery.games[*index].title,
                    Tile::Hidden(id) => &self.hidden_discoveries()[id].title,
                };
                name.to_lowercase()
            });
            if self.games.order == Order::Descending {
                tiles.reverse();
            }
        }
        let add = matches!(self.games.view, View::All | View::Games | View::Programs);
        let count = tiles.len() + usize::from(add);
        let (cols, w, left) = gallery_geometry(ui.available_width());
        let panel_width = gallery_extent(cols, w, count);
        if count == 0 {
            ui.add_space(22.);
            ui.vertical_centered(|ui| {
                caption(
                    ui,
                    if self.desk.game_filter.is_empty() {
                        tr("No games in this view.")
                    } else {
                        tr("No matching games.")
                    },
                )
            });
            self.linked_key_panel_at(ui, left, panel_width);
            return;
        }
        let h = w / COVER_ASPECT + FOOTER + 10.;
        let stride = h + GAP;
        let (r, _) = ui.allocate_exact_size(
            vec2(
                ui.available_width(),
                16. + stride * count.div_ceil(cols) as f32,
            ),
            Sense::hover(),
        );
        for i in 0..count {
            let b = rect(
                r.min,
                left + (w + GAP) * (i % cols) as f32,
                8. + stride * (i / cols) as f32,
                w,
                h,
            );
            if !ui.is_rect_visible(b) {
                continue;
            }
            let item = tiles.get(i);
            if let Some(Tile::Detected(index)) = item {
                let game = self.games.discovery.games[*index].clone();
                self.discovery_tile(ui, b, game);
                continue;
            }
            if let Some(Tile::Hidden(id)) = item {
                if let Some(game) = self.hidden_discoveries().get(id).cloned() {
                    self.hidden_tile(ui, b, id, &game);
                }
                continue;
            }
            let item = match item {
                Some(Tile::Saved(name)) => Some(name),
                _ => None,
            };
            let res = hit(ui, b, ("game-tile", item));
            let hover = res.hovered();
            let mut open = res.clicked();
            if let Some(name) = item {
                let rule = self.game_links().get(name).cloned().unwrap_or_default();
                ui.painter().rect_filled(b, 4, PANEL);
                let picture = cover_bounds(b);
                let availability = self.games.availability.status(&rule);
                let source = self.games.discovery.source_for(name, &rule).cloned();
                if let Some(id) = rule
                    .cover
                    .and_then(|id| self.games.covers.get(ui.ctx(), id))
                {
                    let src = W_ASPECT;
                    let aspect = picture.width() / picture.height();
                    let uv = vec2((aspect / src).min(1.), (src / aspect).min(1.));
                    ui.painter().image(
                        id,
                        picture,
                        Rect::from_center_size(pos2(0.5, 0.5), uv),
                        Color32::WHITE,
                    );
                } else if !discovery_art(
                    ui,
                    picture,
                    &mut self.games.discovery.art,
                    source.as_ref(),
                    rule.program.as_deref(),
                ) {
                    let icon = if self.games.category(name, &rule) == Category::Program {
                        "grid"
                    } else {
                        "games"
                    };
                    self.artwork.symbol(ui, icon, picture.center(), 48.);
                }
                if availability == Availability::Missing && !rule.removed {
                    unavailable_cover(ui, picture);
                }
                if rule.linked() && availability != Availability::Missing {
                    border(ui, b, 4, GREEN);
                } else if hover {
                    border(ui, b, 4, SOFT);
                }
                let mut text_ui = child(ui, footer_bounds(b), ("game-title", name));
                text_ui.vertical_centered(|ui| {
                    ui.add(
                        Label::new(RichText::new(rule.title(name)).size(14.).color(if hover {
                            GREEN
                        } else {
                            INK
                        }))
                        .truncate()
                        .sense(Sense::hover()),
                    );
                    let (state, color) = if rule.removed {
                        (Some("Removed"), SOFT)
                    } else if availability == Availability::Missing {
                        (Some("Unavailable"), SOFT)
                    } else if self.games.in_focus(name, &rule) {
                        (Some("In focus"), GREEN)
                    } else if self.games.monitor.running.contains(name) {
                        (Some("Running"), GREEN)
                    } else if rule.linked() {
                        (Some("Linked"), GREEN)
                    } else {
                        (None, SOFT)
                    };
                    let category =
                        if let Some(source) = self.games.discovery.source_for(name, &rule) {
                            source.store
                        } else {
                            match self.games.category(name, &rule) {
                                Category::Game => tr("Game"),
                                Category::Program => tr("Program"),
                            }
                        };
                    ui.add(
                        Label::new(
                            RichText::new(state.map_or_else(
                                || category.to_owned(),
                                |s| format!("{category} · {}", tr(s)),
                            ))
                            .size(12.)
                            .color(color),
                        )
                        .truncate(),
                    );
                });
                let icons = linked_icon_bounds(b);
                let has_icons = !linked_models(&rule).is_empty();
                if has_icons {
                    paint_linked_icons(&text_ui, &self.artwork, &rule, &self.library, icons, true);
                }
                // Do not cover a device/profile tooltip with the executable path.
                if !has_icons
                    || !ui
                        .ctx()
                        .pointer_hover_pos()
                        .is_some_and(|p| icons.contains(p))
                {
                    res.clone().on_hover_text(rule.executable(name));
                }
                let mut remove = false;
                res.context_menu(|ui| {
                    if self.game_links().contains_key(name)
                        && !rule.removed
                        && ui
                            .button(tr(if rule.linked() {
                                "Remove link"
                            } else {
                                "Remove"
                            }))
                            .clicked()
                    {
                        remove = true;
                        ui.close();
                    }
                    if ui
                        .button(if rule.removed {
                            tr("Restore or delete…")
                        } else {
                            tr("Manage links…")
                        })
                        .clicked()
                    {
                        open = true;
                        ui.close();
                    }
                    if ui.button(tr("Change cover…")).clicked() {
                        self.edit_game(Some(name.clone()));
                        self.games.draft.files.toggle(Kind::Cover, None);
                        ui.close();
                    }
                    if ui.button(tr("Relocate…")).clicked() {
                        self.edit_game(Some(name.clone()));
                        self.games
                            .draft
                            .files
                            .toggle(Kind::Program, rule.program.as_deref());
                        ui.close();
                    }
                });
                if !rule.removed && self.game_links().contains_key(name) {
                    remove |= remove_button(ui, b, ("remove-saved", name), rule.linked());
                }
                if remove {
                    let mut games = self.game_links().clone();
                    if let Some(item) = games.get_mut(name) {
                        self.games.discovery.mark_removed(name, item);
                    }
                    self.save_game_links(games);
                    open = false;
                }
            } else {
                border(ui, b, 4, if hover { GREEN } else { EDGE });
                text(
                    ui,
                    b.center() - vec2(0., 33.),
                    Align2::CENTER_CENTER,
                    "+",
                    53.,
                    SOFT,
                );
                let mut add = child(ui, footer_bounds(b), "add-game-caption");
                add.vertical_centered(|ui| {
                    ui.add(Label::new(RichText::new(tr("Add game or program")).color(INK)).wrap());
                    caption(ui, tr("Drop an application or enter its file name"));
                });
            }
            if open {
                if let Some(name) = item {
                    self.edit_game(Some(name.clone()));
                } else {
                    self.open_add_game(ui.ctx());
                }
            }
        }
        self.linked_key_panel_at(ui, left, panel_width);
    }

    fn discovery_toolbar(&mut self, ui: &mut Ui) {
        let filter_stores = self.games.view == View::Discovered;
        let discovery = &mut self.games.discovery;
        ui.horizontal_wrapped(|ui| {
            if discovery.scanning() {
                ui.spinner();
                ui.label(tr("Looking for installed games…"));
            }
            if filter_stores {
                let stores: BTreeSet<_> = discovery.games.iter().map(|g| g.store).collect();
                ComboBox::from_id_salt("discovery-store")
                    .selected_text(discovery.store.unwrap_or(tr("All storefronts")))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut discovery.store, None, tr("All storefronts"));
                        for store in stores {
                            ui.selectable_value(&mut discovery.store, Some(store), store);
                        }
                    });
            }
        });
        if discovery.failed {
            caption(
                ui,
                tr("Game scan stopped. Try again or browse for a program."),
            );
        }
        if discovery.truncated {
            caption(
                ui,
                tr("Showing the first 2,048 installations. Browse to choose another program."),
            );
        }
    }

    fn discovery_tile(&mut self, ui: &mut Ui, b: Rect, game: crate::games::installed::Install) {
        let identity = format!("{:?}", game.identity);
        let res = hit(
            ui,
            b,
            (
                "discovered-game",
                game.store,
                &game.folder,
                &game.title,
                &game.executable,
                &identity,
            ),
        );
        let hover = res.hovered();
        let picture = cover_bounds(b);
        ui.painter().rect_filled(b, 4, PANEL);
        self.discovery_picture(ui, picture, &game);
        if hover {
            border(ui, b, 4, GREEN);
        }
        let mut label = child(
            ui,
            footer_bounds(b),
            ("detected-title", game.discovery_id()),
        );
        label.vertical_centered(|ui| {
            ui.add(
                Label::new(RichText::new(&game.title).size(14.).color(if hover {
                    GREEN
                } else {
                    INK
                }))
                .truncate()
                .sense(Sense::hover()),
            );
            ui.add(
                Label::new(
                    RichText::new(format!("{} · {}", game.store, tr("Installed")))
                        .size(12.)
                        .color(SOFT),
                )
                .truncate(),
            );
        });
        let open = res.clicked();
        res.clone().on_hover_text(format!(
            "{}\n{}",
            game.store,
            game.executable.as_ref().unwrap_or(&game.folder).display()
        ));
        let mut remove = false;
        res.context_menu(|ui| {
            if ui.button(tr("Remove")).clicked() {
                remove = true;
                ui.close();
            }
        });
        remove |= remove_button(ui, b, ("remove-discovered", game.discovery_id()), false);
        if remove {
            self.hide_discovered_game(&game);
        } else if open {
            self.edit_discovered_game(ui.ctx(), game);
        }
    }

    pub(super) fn discovery_picture(
        &mut self,
        ui: &mut Ui,
        picture: Rect,
        game: &crate::games::installed::Install,
    ) {
        if !discovery_art(ui, picture, &mut self.games.discovery.art, Some(game), None) {
            self.artwork.symbol(ui, "games", picture.center(), 58.);
        }
    }

    fn hidden_tile(
        &mut self,
        ui: &mut Ui,
        b: Rect,
        id: &str,
        game: &crate::games::installed::HiddenGame,
    ) {
        ui.painter().rect_filled(b, 4, PANEL);
        if let Some(source) = self.games.discovery.games.get_id(id).cloned() {
            self.discovery_picture(ui, cover_bounds(b), &source);
        } else {
            self.artwork
                .symbol(ui, "games", cover_bounds(b).center(), 48.);
        }
        let mut label = child(ui, footer_bounds(b), ("hidden-game", id));
        let restore = label
            .vertical_centered(|ui| {
                ui.add(Label::new(RichText::new(&game.title).size(14.)).truncate());
                let state = if game.store.is_empty() {
                    tr("Removed").to_owned()
                } else {
                    format!("{} · {}", game.store, tr("Removed"))
                };
                ui.add(Label::new(RichText::new(state).size(12.).color(SOFT)).truncate());
                ui.button(tr("Restore")).clicked()
            })
            .inner;
        if restore {
            self.restore_discovered_game(id);
        }
    }
}

/// All game views share the same bounded local thumbnail/icon cache.
pub(super) fn discovery_art(
    ui: &Ui,
    picture: Rect,
    art: &mut covers::DiscoveryCache,
    game: Option<&crate::games::installed::Install>,
    executable: Option<&std::path::Path>,
) -> bool {
    let cover = game
        .and_then(|g| g.cover.as_deref())
        .and_then(|path| art.get(ui.ctx(), path, false));
    if let Some(id) = cover {
        let aspect = picture.width() / picture.height().max(1.);
        let uv = vec2(
            (aspect / W_ASPECT).min(1.),
            (W_ASPECT / aspect.max(0.01)).min(1.),
        );
        ui.painter().image(
            id,
            picture,
            Rect::from_center_size(pos2(0.5, 0.5), uv),
            Color32::WHITE,
        );
        return true;
    }
    let icon = game
        .and_then(|g| g.icon.as_deref())
        .and_then(|path| art.get(ui.ctx(), path, true));
    let fallback = executable.or_else(|| game.and_then(|g| g.executable.as_deref()));
    let icon = icon.or_else(|| {
        fallback
            .filter(|p| {
                cfg!(windows)
                    && p.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            })
            .and_then(|path| art.get(ui.ctx(), path, true))
    });
    if let Some(id) = icon {
        ui.painter().image(
            id,
            Rect::from_center_size(
                picture.center(),
                Vec2::splat(80_f32.min(picture.width()).min(picture.height())),
            ),
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
        true
    } else {
        false
    }
}

/// A small, directly painted selection mark. Avoid a second opaque widget
/// background on top of cover artwork.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LinkMark {
    Empty,
    Checked,
    Mixed,
}

pub(super) fn link_mark(
    ui: &mut Ui,
    bounds: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    mark: LinkMark,
    enabled: bool,
    label: &str,
) -> bool {
    let enabled = enabled && ui.is_enabled();
    let response = ui.interact(
        bounds,
        ui.id().with(id),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let r = Rect::from_center_size(bounds.center(), Vec2::splat(18.));
    let color = if enabled {
        if mark != LinkMark::Empty || response.hovered() || response.has_focus() {
            GREEN
        } else {
            INK
        }
    } else {
        SOFT
    };
    if mark != LinkMark::Empty {
        ui.painter().rect_filled(r, 3, color);
    } else {
        // A thin contrasting outline stays visible over both light and dark art.
        border(ui, r.expand(1.), 3, Color32::from_black_alpha(150));
        border(ui, r, 3, color);
    }
    if response.has_focus() {
        border(ui, r.expand(2.), 3, INK);
    }
    let c = r.center();
    let stroke = Stroke::new(2., PANEL);
    match mark {
        LinkMark::Empty => {}
        LinkMark::Checked => {
            ui.painter()
                .line_segment([c + vec2(-5., 0.), c + vec2(-1., 4.)], stroke);
            ui.painter()
                .line_segment([c + vec2(-1., 4.), c + vec2(5., -4.)], stroke);
        }
        LinkMark::Mixed => {
            ui.painter()
                .line_segment([c - vec2(5., 0.), c + vec2(5., 0.)], stroke);
        }
    }
    let response = if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    };
    // The accessible name and keyboard focus remain on the actual hit target.
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::Checkbox,
            enabled,
            mark != LinkMark::Empty,
            label,
        )
    });
    enabled && response.on_hover_text(label).clicked()
}

fn remove_button(
    ui: &mut Ui,
    card: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    linked: bool,
) -> bool {
    if card.width() < 40. || !ui.rect_contains_pointer(card) {
        return false;
    }
    let action = tr(if linked { "Remove link" } else { "Remove" });
    let bounds = Rect::from_min_size(card.right_top() + vec2(-30., 6.), vec2(24., 24.));
    let response = hit(ui, bounds, id);
    let c = bounds.center();
    let color = if response.hovered() {
        Color32::LIGHT_RED
    } else {
        Color32::WHITE
    };
    for (a, b) in [
        (vec2(-5., -5.), vec2(5., 5.)),
        (vec2(-5., 5.), vec2(5., -5.)),
    ] {
        ui.painter().line_segment(
            [c + a, c + b],
            Stroke::new(3.5, Color32::from_black_alpha(160)),
        );
        ui.painter()
            .line_segment([c + a, c + b], Stroke::new(1.6, color));
    }
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, action));
    response.on_hover_text(action).clicked()
}

const GAP: f32 = 12.;
const FOOTER: f32 = 76.;
const COVER_ASPECT: f32 = 1.91;

fn gallery_geometry(available: f32) -> (usize, f32, f32) {
    let inner = (available - 24.).max(1.);
    let cols = ((inner + GAP) / (220. + GAP)).floor().max(1.) as usize;
    let width = ((inner - GAP * (cols - 1) as f32) / cols as f32).max(1.);
    let total = width * cols as f32 + GAP * (cols - 1) as f32;
    (cols, width, ((available - total) * 0.5).max(0.))
}

fn gallery_extent(columns: usize, width: f32, count: usize) -> f32 {
    let occupied = count.clamp(1, columns);
    let extent = width * occupied as f32 + GAP * (occupied - 1) as f32;
    if count == 0 {
        (width * columns as f32 + GAP * (columns - 1) as f32).min(720.)
    } else {
        extent
    }
}

fn cover_bounds(b: Rect) -> Rect {
    let inset = 5_f32.min(b.width() * 0.2);
    Rect::from_min_max(b.min + vec2(inset, 5.), b.max - vec2(inset, FOOTER + 5.))
}

fn footer_bounds(b: Rect) -> Rect {
    let inset = 9_f32.min(b.width() * 0.2);
    Rect::from_min_max(
        b.left_bottom() + vec2(inset, -FOOTER + 2.),
        b.max - vec2(inset, 3.),
    )
}

fn unavailable_cover(ui: &Ui, picture: Rect) {
    ui.painter()
        .rect_filled(picture, 3, Color32::from_black_alpha(165));
    let center = picture.center();
    if picture.width() >= 65. {
        ui.painter()
            .circle_stroke(center - vec2(0., 9.), 13., Stroke::new(2., INK));
        ui.painter().line_segment(
            [center + vec2(-8., -1.), center + vec2(8., -17.)],
            Stroke::new(2., INK),
        );
    }
    // The full translated status also appears in the footer.
}

pub(super) fn linked_models(rule: &Game) -> BTreeSet<u16> {
    use crate::studio::Output;
    rule.local_inputs()
        .map(|key| key.device_model())
        .chain(rule.devices.keys().copied())
        .chain(rule.audio.keys().copied())
        .chain(
            rule.scenes
                .keys()
                .chain(rule.profile_lighting.keys())
                .map(|out| match out {
                    Output::Mouse => WIRED,
                    Output::Dock => DOCK,
                    Output::Product(model) => *model,
                }),
        )
        .collect()
}

const LINK_ICON_SIZE: f32 = 24.;
const LINK_ICON_GAP: f32 = 6.;
const LINK_OVERFLOW_WIDTH: f32 = 36.;

fn linked_icon_bounds(tile: Rect) -> Rect {
    let footer = footer_bounds(tile);
    Rect::from_min_size(
        pos2(footer.left(), tile.bottom() - LINK_ICON_SIZE - 7.),
        vec2(footer.width(), LINK_ICON_SIZE),
    )
}

/// Reserve space for the overflow count only when not all devices fit.
fn linked_icon_layout(available: f32, count: usize) -> (usize, f32) {
    if count == 0 || available <= 0. {
        return (0, 0.);
    }
    let stride = LINK_ICON_SIZE + LINK_ICON_GAP;
    let all = count as f32 * stride - LINK_ICON_GAP;
    if all <= available {
        return (count, all);
    }
    let show =
        (((available - LINK_OVERFLOW_WIDTH).max(0.) / stride).floor() as usize).min(count - 1);
    let width = show as f32 * stride + LINK_OVERFLOW_WIDTH.min(available);
    (show, width)
}

fn linked_icon_tooltip(rule: &Game, library: &Library, model: u16) -> String {
    let mut lines = vec![device_name(model)];
    lines.extend(
        rule.local_inputs()
            .filter(|key| key.device_model() == model)
            .map(|key| key.profile.clone()),
    );
    if let Some(slot) = rule.devices.get(&model) {
        let name = slots::bank_name(rule, library, model).unwrap_or(&slot.label);
        lines.push(trf!("{0} · Slot {1}", name, slot.id));
    }
    for (_, name) in rule
        .profile_lighting
        .iter()
        .filter(|(out, _)| output_model(**out) == model)
    {
        lines.push(format!("{} · {name}", tr("Lighting")));
    }
    for (_, name) in rule
        .scenes
        .iter()
        .filter(|(out, _)| output_model(**out) == model)
    {
        lines.push(format!("{} · {name}", tr("Studio")));
    }
    if rule.audio.contains_key(&model) {
        lines.push(tr("Audio").to_owned());
    }
    lines.join("\n")
}

fn paint_linked_icons(
    ui: &Ui,
    artwork: &art::Artwork,
    rule: &Game,
    library: &Library,
    bounds: Rect,
    centered: bool,
) {
    let models = linked_models(rule);
    if models.is_empty() {
        return;
    }
    let (show, width) = linked_icon_layout(bounds.width(), models.len());
    let left = if centered {
        bounds.center().x - width * 0.5
    } else {
        bounds.left()
    };
    let y = bounds.center().y;
    for (i, &model) in models.iter().take(show).enumerate() {
        let center = pos2(
            left + i as f32 * (LINK_ICON_SIZE + LINK_ICON_GAP) + LINK_ICON_SIZE * 0.5,
            y,
        );
        let r = Rect::from_center_size(center, Vec2::splat(LINK_ICON_SIZE));
        if let Some(product) = PRODUCTS.get(&model) {
            artwork.device_symbol(ui, product.family, center, 23.);
        } else {
            artwork.symbol(ui, "usb", center, 22.);
        }
        ui.interact(r, ui.id().with(("linked-icon", model)), Sense::hover())
            .on_hover_text(linked_icon_tooltip(rule, library, model));
    }
    if show < models.len() && width > 0. {
        let r = Rect::from_min_max(
            pos2(
                left + show as f32 * (LINK_ICON_SIZE + LINK_ICON_GAP),
                bounds.top(),
            ),
            pos2(left + width, bounds.bottom()),
        );
        let label = format!("+{}", models.len() - show);
        let galley = input_line(ui, &label, 12., r.width(), SOFT);
        ui.painter()
            .galley(r.center() - galley.size() * 0.5, galley, SOFT);
        ui.interact(r, ui.id().with("linked-icon-overflow"), Sense::hover())
            .on_hover_text(
                models
                    .iter()
                    .skip(show)
                    .map(|&model| linked_icon_tooltip(rule, library, model))
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            );
    }
}

/// The edit dialog retains a compact, left-aligned summary.
pub(super) fn linked_icons(ui: &mut Ui, artwork: &art::Artwork, rule: &Game, library: &Library) {
    let (_, width) = linked_icon_layout(ui.available_width(), linked_models(rule).len());
    if width > 0. {
        let (bounds, _) = ui.allocate_exact_size(vec2(width, LINK_ICON_SIZE), Sense::hover());
        paint_linked_icons(ui, artwork, rule, library, bounds, false);
    }
}

const W_ASPECT: f32 = 480. / 272.;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_keep_removed_games_hidden_even_with_polling_rules_and_sort_by_session() {
        let mut state = State::default();
        let mut linked = Game {
            title: "Zebra".into(),
            ..Default::default()
        };
        linked.devices.insert(1, Slot::named(1, "One"));
        let games = BTreeMap::from([
            ("z".into(), linked),
            ("a".into(), Game::default()),
            (
                "b".into(),
                Game {
                    removed: true,
                    ..Default::default()
                },
            ),
        ]);
        assert_eq!(state.tiles(&games, "b,c", ""), ["a", "c", "z"]);
        state.view = View::Removed;
        assert_eq!(state.tiles(&games, "b,c", ""), ["b"]);
        state.view = View::Linked;
        assert_eq!(state.tiles(&games, "b,c", "eb"), ["z"]);
        state.view = View::All;
        state.monitor.stats.insert("z".into(), (1, 4));
        state.monitor.stats.insert("a".into(), (2, 1));
        state.order = Order::Most;
        assert_eq!(state.tiles(&games, "", ""), ["z", "a"]);
        state.order = Order::Recent;
        assert_eq!(state.tiles(&games, "", ""), ["a", "z"]);
    }

    #[test]
    fn categories_and_availability_are_independent_of_links_and_hidden_state() {
        let state = State::default();
        let mut game = Game {
            category: Some(Category::Game),
            ..Game::new_link()
        };
        game.devices.insert(WIRED, Slot::named(1, "Game profile"));
        let mut program = game.clone();
        program.category = Some(Category::Program);
        let mut hidden = game.clone();
        hidden.removed = true;
        let entries = BTreeMap::from([
            ("game.exe".into(), game.clone()),
            ("program.exe".into(), program.clone()),
            ("hidden.exe".into(), hidden.clone()),
        ]);
        assert_eq!(state.tiles_in(View::Games, &entries, "", ""), ["game.exe"]);
        assert_eq!(
            state.tiles_in(View::Programs, &entries, "", ""),
            ["program.exe"]
        );
        assert_eq!(
            state.tiles_in(View::Removed, &entries, "", ""),
            ["hidden.exe"]
        );
        assert!(View::Unavailable.matches(&game, Category::Game, Availability::Missing));
        assert!(!View::Unavailable.matches(&game, Category::Game, Availability::Unknown));
        assert!(!View::Unavailable.matches(&hidden, Category::Game, Availability::Missing));
        assert!(View::Linked.matches(&program, Category::Program, Availability::Missing));
        assert_eq!(linked_models(&program), BTreeSet::from([WIRED]));
        let previous = Game {
            local_approval: Some([42; 32]),
            ..game.clone()
        };
        let mut reclassified = previous.clone();
        reclassified.category = Some(Category::Program);
        reclassified.retain_approval(Some(&previous));
        assert_eq!(reclassified.local_approval, previous.local_approval);
        assert_eq!(reclassified.devices, previous.devices);
        let decoded: crate::games::Games =
            serde_json::from_slice(&serde_json::to_vec(&entries).unwrap()).unwrap();
        assert_eq!(decoded, entries);
    }

    #[test]
    fn linked_icons_center_and_reserve_overflow_without_clipping() {
        for width in [20., 24., 50., 60., 100., 200., 400.] {
            for count in 0..=20 {
                let (show, used) = linked_icon_layout(width, count);
                assert!(show <= count && used <= width && used >= 0.);
                if count == 0 {
                    assert_eq!((show, used), (0, 0.));
                } else if show == count {
                    assert_eq!(used, count as f32 * 30. - 6.);
                } else {
                    assert!(used >= LINK_OVERFLOW_WIDTH.min(width));
                }
            }
        }
        assert_eq!(linked_icon_layout(100., 1), (1, 24.));
        assert_eq!(linked_icon_layout(100., 2), (2, 54.));
        assert_eq!(linked_icon_layout(100., 5), (2, 96.));
    }

    #[test]
    fn linked_icon_tooltips_keep_the_actual_profile_for_each_model() {
        let game = Game {
            mouse: Some(crate::games::LocalKeys {
                model: WIRED,
                profile: "GameOnly".into(),
            }),
            devices: BTreeMap::from([(0x1234, Slot::named(2, "Second bank"))]),
            ..Game::new_link()
        };
        let library = Library::default();
        let mouse = linked_icon_tooltip(&game, &library, WIRED);
        let other = linked_icon_tooltip(&game, &library, 0x1234);
        assert!(mouse.ends_with("\nGameOnly"));
        assert!(!mouse.contains("Second bank"));
        assert!(other.contains("Second bank"));
        assert!(!other.contains("GameOnly"));
    }

    #[test]
    fn search_and_sort_fit_the_visible_game_and_device_rows() {
        use crate::i18n::Language;
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        app.desk.game_filter = "Example".into();
        let original = Language::current();
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            for page in [Screen::Games, Screen::LinkedDevices] {
                app.page = page;
                for width in [920., 1280.] {
                    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(width, 350.));
                    let output = crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            screen_rect: Some(bounds),
                            ..Default::default()
                        },
                        |ui| {
                            app.game_gallery_menus(ui);
                            assert!(ui.min_rect().right() <= bounds.right() + 1.);
                        },
                    );
                    for label in [app.games.order.label(), app.games.view.label()] {
                        if page == Screen::LinkedDevices && label == app.games.view.label() {
                            continue;
                        }
                        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                            Shape::Text(t) if t.galley.text() == tr(label) && !t.galley.elided
                                && shape.clip_rect.expand(1.).contains_rect(t.visual_bounding_rect()))),
                            "{} {label} at {width}", language.code());
                    }
                }
            }
        }
        original.activate();
    }

    #[test]
    fn gallery_geometry_fits_narrow_and_wide_content() {
        assert!(gallery_geometry(1920.).0 >= 8);
        for available in [160., 280., 450., 768., 1024., 1920., 2560.] {
            let (cols, width, left) = gallery_geometry(available);
            assert!(cols >= 1 && width > 0. && left >= 0.);
            let right = left + cols as f32 * width + (cols - 1) as f32 * GAP;
            assert!(right <= available + 0.01);
            let tile =
                Rect::from_min_size(Pos2::ZERO, vec2(width, width / COVER_ASPECT + FOOTER + 10.));
            assert!(tile.contains_rect(cover_bounds(tile)));
            assert!(tile.contains_rect(footer_bounds(tile)));
            assert!(cover_bounds(tile).bottom() < footer_bounds(tile).top());
            assert!(footer_bounds(tile).contains_rect(linked_icon_bounds(tile)));
            for count in [0, 1, cols, cols + 1] {
                assert!(left + gallery_extent(cols, width, count) <= available + 0.01);
            }
        }
    }
}

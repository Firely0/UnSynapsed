//! Game tiles and the filters shared by the game and device views.
use super::*;
use std::cmp::Reverse;

#[derive(Copy, Clone, Default, PartialEq, Eq)]
pub(super) enum View {
    #[default]
    All,
    Linked,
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
    fn label(self) -> &'static str {
        match self {
            Self::All => "All games",
            Self::Linked => "Linked games",
            Self::Removed => "Removed games",
        }
    }
    fn matches(self, g: &Game) -> bool {
        match self {
            Self::All => !g.removed,
            Self::Linked => g.linked(),
            Self::Removed => g.removed,
        }
    }
}
impl Order {
    fn label(self) -> &'static str {
        match self {
            Self::Ascending => "Name (A - Z)",
            Self::Descending => "Name (Z - A)",
            Self::Recent => "Last played",
            Self::Most => "Most played",
        }
    }
}
impl State {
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
                view.matches(g)
                    && (n.to_lowercase().contains(&filter)
                        || g.title.to_lowercase().contains(&filter))
            })
            .map(|(n, _)| n.clone())
            .collect::<Vec<_>>();
        if view == View::All {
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

impl App {
    pub(in crate::ui) fn game_gallery_menus(&mut self, ui: &mut Ui, right: Pos2) {
        let order_label = tr("Order");
        let views_label = tr("Views");
        // Grow left into the space between the section tabs and the filters.
        let order_x = -168. - (text_width(ui, order_label, 14.) + 10.).max(45.);
        let views_width = [
            View::All.label(),
            View::Linked.label(),
            View::Removed.label(),
            "Linked devices",
        ]
        .into_iter()
        .map(|label| text_width(ui, tr(label), 14.) + 44.)
        .fold(160., f32::max)
        .min(215.);
        let views_x = order_x - views_width - 11.;
        let label_x = views_x - (text_width(ui, views_label, 14.) + 10.).max(47.);
        label_at(ui, right, label_x, 102., views_label);
        let mut views = child(
            ui,
            rect(right, views_x, 88., views_width, 31.),
            "game-views",
        );
        let label = if self.page == Screen::LinkedDevices {
            "Linked devices"
        } else {
            self.games.view.label()
        };
        ComboBox::from_id_salt("views")
            .width(views_width)
            .truncate()
            .selected_text(tr(label))
            .show_ui(&mut views, |ui| {
                for v in [View::All, View::Linked, View::Removed] {
                    if ui
                        .selectable_label(label == v.label(), tr(v.label()))
                        .clicked()
                    {
                        self.go(Screen::Games);
                        self.games.view = v;
                    }
                }
                if ui
                    .selectable_label(self.page == Screen::LinkedDevices, tr("Linked devices"))
                    .clicked()
                {
                    self.go(Screen::LinkedDevices);
                }
            });
        label_at(ui, right, order_x, 102., order_label);
        let mut order = child(ui, rect(right, -168., 88., 160., 31.), "game-order");
        ComboBox::from_id_salt("order")
            .width(160.)
            .truncate()
            .selected_text(tr(self.games.order.label()))
            .show_ui(&mut order, |ui| {
                for o in [
                    Order::Ascending,
                    Order::Descending,
                    Order::Recent,
                    Order::Most,
                ] {
                    let r = ui.selectable_value(&mut self.games.order, o, tr(o.label()));
                    if matches!(o, Order::Recent | Order::Most) {
                        r.on_hover_text(tr("Only this session. No play history is saved."));
                    }
                }
            });
    }
    pub(in crate::ui) fn games(&mut self, ui: &mut Ui) {
        self.game_key_status(ui);
        self.linked_key_panel(ui);
        self.imported_game_choices(ui);
        let names = self
            .games
            .tiles(self.game_links(), &self.p.games, &self.desk.game_filter);
        let count = names.len() + usize::from(self.games.view == View::All);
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
            return;
        }
        let cols = (((ui.available_width() - 40.) / 310.) as usize).max(1);
        let w = ((ui.available_width() - 40.) / cols as f32 - 20.).min(315.);
        let (r, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), 240. * count.div_ceil(cols) as f32),
            Sense::hover(),
        );
        for i in 0..count {
            let b = rect(
                r.min,
                30. + (w + 20.) * (i % cols) as f32,
                14. + 240. * (i / cols) as f32,
                w,
                220.,
            );
            if !ui.is_rect_visible(b) {
                continue;
            }
            let item = names.get(i);
            let res = hit(ui, b, ("game-tile", item));
            let hover = res.hovered();
            let mut open = res.clicked();
            if let Some(name) = item {
                let rule = self.game_links().get(name).cloned().unwrap_or_default();
                ui.painter().rect_filled(b, 4, PANEL);
                let picture = Rect::from_min_max(b.min + vec2(5., 5.), b.max - vec2(5., 60.));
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
                } else {
                    self.artwork.symbol(ui, "games", picture.center(), 58.);
                }
                if hover {
                    border(ui, b, 4, GREEN);
                }
                let mut text_ui = child(
                    ui,
                    Rect::from_min_max(b.left_bottom() + vec2(10., -56.), b.max - vec2(10., 0.)),
                    ("game-title", name),
                );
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
                        (tr("Removed"), SOFT)
                    } else if self.games.in_focus(name, &rule) {
                        (tr("In focus"), GREEN)
                    } else if self.games.monitor.running.contains(name) {
                        (tr("Running"), GREEN)
                    } else if rule.linked() {
                        (tr("Linked"), GREEN)
                    } else {
                        (tr("No links"), SOFT)
                    };
                    ui.label(RichText::new(state).size(12.).color(color));
                });
                res.clone().on_hover_text(rule.executable(name));
                res.context_menu(|ui| {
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
                text(
                    ui,
                    b.center() + vec2(0., 57.),
                    Align2::CENTER_CENTER,
                    tr("ADD A GAME/PROGRAM\nOR DRAG AND DROP HERE"),
                    13.,
                    INK,
                );
            }
            if open {
                self.edit_game(item.cloned());
            }
        }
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
}

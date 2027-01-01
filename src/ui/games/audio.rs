//! Reuse the Linked Games library and process monitor for sound and haptics.
//! Rules switch a preset or local curve. Recording and audio monitoring are never armed
//! by a game launch.
use super::*;
mod curves;
use crate::catalog::{
    Product,
    game_audio::{self as audio, Field, Mode},
};

fn choose(
    ui: &mut Ui,
    id: impl eframe::egui::AsIdSalt,
    current: &Mode,
    options: &[Mode],
) -> Option<Mode> {
    let mut pick = current.clone();
    ComboBox::from_id_salt(id)
        .width(ui.available_width().clamp(103., 260.))
        .truncate()
        .selected_text(tr(current.label()))
        .show_ui(ui, |ui| {
            for choice in options {
                ui.selectable_value(&mut pick, choice.clone(), tr(choice.label()));
            }
        });
    (pick != *current).then_some(pick)
}
pub(super) fn linked(ui: &mut Ui, g: &mut Game, model: u16) {
    let Some(p) = PRODUCTS.get(&model) else {
        return;
    };
    let mut set = g.audio.get(&model).cloned().unwrap_or_default();
    for field in Field::ALL {
        let choices = set.choices(field, p);
        if choices.is_empty() && set.get(field).is_none() {
            continue;
        }
        ui.label(tr(field.column()));
        let mut pick = set.get(field).cloned();
        ComboBox::from_id_salt(("game-audio", model, field))
            .width(ui.available_width().max(1.))
            .truncate()
            .selected_text(pick.as_ref().map_or(tr("None"), |mode| tr(mode.label())))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut pick, None, tr("None"));
                for mode in choices {
                    let label = tr(mode.label());
                    ui.selectable_value(&mut pick, Some(mode.clone()), label);
                }
            });
        if pick.as_ref() != set.get(field) {
            set.set(field, pick);
        }
    }
    if set.empty() {
        g.audio.remove(&model);
    } else {
        g.audio.insert(model, set);
    }
}

impl App {
    pub(in crate::ui) fn game_tone(&self, model: u16) -> Option<&Mode> {
        self.games.mixes.get(&model)?.get(audio::Output)
    }
    pub(in crate::ui) fn game_curves(&self, model: u16) -> Option<(&audio::Curves, audio::Style)> {
        let mix = self.games.mixes.get(&model)?;
        let Mode::Title(style) = mix.get(audio::Output)? else {
            return None;
        };
        Some((mix.curves()?, *style))
    }
    #[cfg(test)]
    pub(in crate::ui) fn simulate_title_audio(&mut self, model: u16, set: audio::Profiles) {
        self.games.mixes.insert(model, set);
    }
    pub(super) fn update_game_audio(&mut self) {
        let desired = audio::wanted(self.game_links(), &self.games.active);
        if self.games.mixes != desired {
            self.games.mixes = desired;
            self.follow_game_monitor();
        }
        let next = audio::commands(&self.games.mixes, &self.hardware.connected, |pid| {
            self.hardware.arrival(pid)
        });
        if self.games.presets != next {
            if self.worker.submit(Job::GamePresets(next.clone())).is_err() {
                self.worker_stopped();
                return;
            }
            self.games.presets = next;
        }
    }
    pub(in crate::ui) fn game_preset_results(&mut self, reports: Vec<audio::Report>) {
        let mut errors = Vec::new();
        for report in reports {
            let pid = report.pid;
            if self.hardware.selected == Some(pid)
                && self.hardware.connected.contains(&pid)
                && let Some((_, read, next)) = self
                    .hardware
                    .readings
                    .iter_mut()
                    .find(|(c, _, _)| *c == report.control)
            {
                *next = report.result.as_ref().ok().copied();
                read.clone_from(&report.result);
                self.hardware.refresh_preview = true;
            }
            if let Err(e) = report.result {
                errors.push(format!("{} · {e}", device_name(pid)));
            }
        }
        if !errors.is_empty() {
            self.info(format!("Check the game preset. {}", errors.join("\n")));
        }
    }
    pub(in crate::ui) fn game_profile_card(&mut self, ui: &mut Ui, p: &Product, field: Field) {
        crate::ui::style::software_heading(ui, tr(field.title()));
        let mut edit = None;
        let mut add = false;
        let mut browse = false;
        let mut linked = Vec::new();
        let mut other = Vec::new();
        for (name, g) in self.game_links().iter().filter(|(_, g)| !g.removed) {
            let display = g.title(name);
            if let Some(set) = g.audio.get(&p.model)
                && let Some(rule) = set.get(field)
            {
                linked.push((display, name, rule, set));
            } else {
                other.push((display, name, g.filename(name)));
            }
        }
        linked.sort_by_cached_key(|(label, ..)| label.to_lowercase());
        other.sort_by_cached_key(|(label, ..)| label.to_lowercase());
        let running = &self.games.active;
        let active = running
            .iter()
            .rev()
            .find(|name| linked.iter().any(|(_, n, ..)| n == name));
        let id = ui.id().with(("add-game", p.model, field));
        let mut picker = ui.data(|d| d.get_temp::<String>(id));
        let wide = ui.available_width() >= 333.;
        let options = field.choices(p);
        let mut title_options = options.clone();
        if field == audio::Output {
            title_options.extend(audio::Style::ALL.map(Mode::Title));
        }
        let mut new_curves = None;
        if !linked.is_empty() {
            if wide {
                ui.columns(2, |cols| {
                    overline(&mut cols[0], tr("Games & Programs"));
                    overline(&mut cols[1], tr(field.column()));
                });
            } else {
                caption(ui, tr(field.column()));
            }
            ScrollArea::vertical()
                .id_salt(("rules", field))
                .max_height(215.)
                .show(ui, |ui| {
                    for &(title, name, value, set) in &linked {
                        let choices = if set.curves().is_some() {
                            &title_options
                        } else {
                            &options
                        };
                        ui.push_id(name, |ui| {
                            let color = if active == Some(name) {
                                GREEN
                            } else {
                                ui.visuals().text_color()
                            };
                            let label = |ui: &mut Ui| {
                                ui.add(Label::new(RichText::new(title).color(color)).truncate())
                                    .on_hover_text(format!("{title}\n{name}"));
                            };
                            let mut controls = |ui: &mut Ui| {
                                ui.horizontal(|ui| {
                                    let width = (ui.available_width() - 35.).max(82.);
                                    ui.allocate_ui_with_layout(
                                        vec2(width, 24.),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            if let Some(choice) =
                                                choose(ui, "output", value, choices)
                                            {
                                                edit = Some((name.clone(), Some(choice)));
                                            }
                                        },
                                    );
                                    if small(ui, "×")
                                        .on_hover_text(tr("Remove this link"))
                                        .clicked()
                                    {
                                        edit = Some((name.clone(), None));
                                    }
                                });
                            };
                            if wide {
                                ui.columns(2, |cols| {
                                    label(&mut cols[0]);
                                    controls(&mut cols[1]);
                                });
                            } else {
                                label(ui);
                                controls(ui);
                            }
                        });
                    }
                });
            if field == audio::Output {
                new_curves = curves::show(ui, p, &linked, active);
            }
        }
        if ui
            .horizontal_wrapped(|ui| {
                command(
                    ui,
                    if picker.is_some() {
                        tr("Close list")
                    } else {
                        tr("Add Games & Programs")
                    },
                )
                .clicked()
            })
            .inner
        {
            picker = if picker.is_none() {
                Some(String::new())
            } else {
                None
            };
        }
        if let Some(query) = &mut picker {
            ui.add(
                TextEdit::singleline(query)
                    .hint_text(tr("Search Linked Games"))
                    .desired_width(ui.available_width()),
            );
            let find = query.to_lowercase();
            ScrollArea::vertical()
                .id_salt(("library", field))
                .max_height(175.)
                .show(ui, |ui| {
                    for (title, name, file) in other.iter().filter(|(title, _, file)| {
                        title.to_lowercase().contains(&find) || file.to_lowercase().contains(&find)
                    }) {
                        if ui
                            .add_sized(
                                [ui.available_width(), 26.],
                                Button::selectable(false, *title).truncate(),
                            )
                            .on_hover_text(*file)
                            .clicked()
                        {
                            edit = Some(((*name).clone(), Some(Mode::Current)));
                        }
                    }
                });
            ui.horizontal_wrapped(|ui| {
                add = command(ui, tr("Browse…")).clicked();
                browse = command(ui, tr("Running programs")).clicked();
            });
        }
        if let Some((name, value)) = edit {
            let mut games = self.game_links().clone();
            if let Some(game) = games.get_mut(&name) {
                let rules = game.audio.entry(p.model).or_default();
                rules.set(field, value);
                if rules.empty() {
                    game.audio.remove(&p.model);
                }
                if self.save_game_links(games) {
                    picker = None;
                }
            }
        } else if let Some((name, curves, style)) = new_curves {
            let mut games = self.game_links().clone();
            if let Some(set) = games.get_mut(&name).and_then(|g| g.audio.get_mut(&p.model))
                && set.select_curves(curves, style)
            {
                self.save_game_links(games);
            }
        }
        if add || browse {
            picker = None;
            self.edit_game(None);
            let d = &mut self.games.draft;
            d.rule
                .audio
                .entry(p.model)
                .or_default()
                .set(field, Some(Mode::Current));
            d.files
                .toggle(if add { Kind::Program } else { Kind::Running }, None);
        }
        ui.data_mut(|d| {
            if let Some(query) = picker {
                d.insert_temp(id, query);
            } else {
                d.remove::<String>(id);
            }
        });
        if field.native(p) {
            caption(
                ui,
                tr(
                    "A linked program can recall a device preset. Closing it restores the previous preset unless you changed it.",
                ),
            );
        } else if field == audio::Output
            && p.controls.contains(&crate::catalog::Control::PlaybackEq)
        {
            caption(
                ui,
                tr(
                    "Linked EQ runs in the local audio monitor. It leaves the speaker’s saved curve untouched.",
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_game_profile_card_hides_unused_columns() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for field in Field::ALL {
            let p = PRODUCTS
                .values()
                .find(|p| field.available(p.model))
                .expect("supported game profile card");
            for width in [280., 520.] {
                let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(width);
                    app.game_profile_card(ui, p, field);
                });
                let shown = |label: &str| {
                    output
                        .shapes
                        .iter()
                        .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == tr(label)))
                };
                assert!(shown("Add Games & Programs"));
                assert!(!shown("Games & Programs"));
                assert!(!shown(field.column()));
            }
        }
        assert!(app.pending.is_none());
    }
}

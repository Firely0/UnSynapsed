//! Snapshot the available outputs once per frame, including direct slots.
use super::*;

pub(super) struct Rows<'a> {
    app: &'a App,
    current: bool,
    slots: Vec<Selection>,
    readers: BTreeMap<u16, slots::Reader>,
    scenes: BTreeMap<String, crate::studio::Program>,
}

impl<'a> Rows<'a> {
    pub(super) fn new(app: &'a App, current: bool) -> Self {
        Self {
            app,
            current,
            slots: app.game_choices(),
            readers: app.slot_readers(),
            scenes: app.room_scenes(),
        }
    }

    fn available(&self, game: &Game, part: &Part) -> bool {
        match part {
            // Local input links carry their own review state.
            Part::Input(..) => true,
            Part::Slot(model, _) => self
                .app
                .game_slot(game, *model, &self.slots, &self.readers)
                .is_some(),
            Part::Lighting(target, name) => self.app.lighting_profile(*target, name).is_some(),
            Part::Scene(target, name) => self
                .scenes
                .get(name)
                .is_some_and(|s| self.app.scene_supported(s, *target)),
            Part::Audio(model, field, _) => {
                field.available(*model) && self.app.hardware.profile_connection(*model).is_some()
            }
        }
    }

    pub(super) fn draw(&self, ui: &mut Ui, id: &str) -> Option<Edit> {
        let game = &self.app.game_links()[id];
        let mut edit = None;
        ui.push_id(("device-links", id), |ui| {
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled_ui(self.current, |ui| command(ui, game.title(id)))
                    .inner
                    .on_hover_text(game.executable(id))
                    .clicked()
                {
                    edit = Some(Edit::Open(Some(id.to_owned())));
                }
                if game.removed {
                    ui.label(tr("Paused"));
                } else if self.app.games.in_focus(id, game) {
                    ui.colored_label(GREEN, tr("In focus"));
                } else if self.app.games.monitor.running.iter().any(|n| n == id) {
                    ui.colored_label(GREEN, tr("Running"));
                }
            });
            let parts = Part::all(game);
            if parts.is_empty() {
                caption(ui, tr("No links"));
            }
            let status = self.app.input_link_status(id, game);
            for (i, part) in parts.into_iter().enumerate() {
                ui.push_id(i, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let label = part.label(game, &self.app.library);
                        ui.label(match &part {
                            Part::Input(_, mouse) => {
                                let dpi = if *mouse && game.local_dpi {
                                    " · DPI"
                                } else {
                                    ""
                                };
                                format!("{label}{dpi} · {} · {status}", tr("While focused"))
                            }
                            _ if game.while_focused => format!("{label} · {}", tr("While focused")),
                            _ => format!("{label} · {}", tr("While running")),
                        });
                        if let Part::Slot(model, _) = &part
                            && game.uses_local_device(*model)
                        {
                            ui.colored_label(
                                SOFT,
                                trf!(
                                    "Choose either a local profile or an onboard slot for {0}.",
                                    device_name(*model)
                                ),
                            );
                        } else if !self.available(game, &part) {
                            ui.colored_label(SOFT, tr("Unavailable"));
                        }
                        if self.current
                            && !game.removed
                            && self
                                .app
                                .games
                                .profile
                                .as_ref()
                                .is_none_or(|filter| match &part {
                                    Part::Input(key, _) => key.device_model() == filter.model,
                                    Part::Slot(model, _) | Part::Audio(model, ..) => {
                                        *model == filter.model
                                    }
                                    Part::Lighting(target, _) | Part::Scene(target, _) => {
                                        *target == Output::model(filter.model)
                                    }
                                })
                            && small(ui, tr("Remove link")).clicked()
                        {
                            edit = Some(Edit::Remove(id.to_owned(), part));
                        }
                    });
                });
            }
        });
        edit
    }
}

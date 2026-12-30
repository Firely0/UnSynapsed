//! Browse the same associations counted by the profile menu. A direct slot,
//! audio preset or scene can be a sibling, but it has no local profile name.
use super::*;
use crate::{
    catalog::{
        game_audio::{Field, Mode},
        units::Unit,
    },
    games::LocalKeys,
    studio::Output,
};

mod rows;

#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Filter {
    model: u16,
    source: Source,
    name: String,
}

/// A menu click and the resulting view use one snapshot. Two devices with
/// the same model may have different libraries; a receiver can outlive a child.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(in crate::ui) struct Source {
    endpoint: u16,
    unit: Option<Unit>,
    workspace: Option<Unit>,
    child: Option<(u16, Option<(usize, u8)>)>,
}

impl Source {
    pub(in crate::ui) fn confirmed(self) -> bool {
        self.unit.is_some() && !matches!(self.child, Some((_, None)))
    }
    pub(in crate::ui) fn confirmed_usb(self) -> bool {
        self.confirmed() && self.unit.is_some_and(|u| !u.bluetooth)
    }

    pub(in crate::ui) fn capture(app: &App, model: u16, endpoint: u16) -> Self {
        let unit = app.hardware.arrival(endpoint);
        let radio = ROUTES
            .iter()
            .find(|r| model == WIRED && r.id == endpoint)
            .and_then(|r| r.paired())
            .or_else(|| {
                app.hardware
                    .radios
                    .contains_key(&endpoint)
                    .then_some(endpoint)
            });
        Self {
            endpoint,
            unit,
            workspace: app.devices.current.map(|(u, _)| u),
            child: radio.map(|id| {
                let slot = unit
                    .and_then(|u| app.hardware.receiver_slots.get(&u.pid))
                    .and_then(|directory| directory.awake_slot(id));
                (id, slot)
            }),
        }
    }
}

#[derive(PartialEq, Eq)]
pub(in crate::ui) struct Browse {
    profile: Option<Filter>,
    query: String,
    view: gallery::View,
    order: gallery::Order,
}

fn bank_name<'a>(game: &Game, library: &'a Library, model: u16) -> Option<&'a str> {
    if game.direct_slots.contains(&model) {
        return None;
    }
    let id = game.devices.get(&model)?.id;
    if model == WIRED {
        library.onboard.get(&id)
    } else {
        library.products.get(&model)?.onboard.get(&id)
    }
    .map(String::as_str)
}

pub(in crate::ui) fn profile_linked(
    game: &Game,
    library: &Library,
    model: u16,
    name: &str,
) -> bool {
    game.local_inputs()
        .any(|k| k.model == model && k.profile == name)
        || game
            .profile_lighting
            .get(&Output::model(model))
            .is_some_and(|n| n == name)
        || bank_name(game, library, model) == Some(name)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Input(LocalKeys, bool),
    Slot(u16, Slot),
    Lighting(Output, String),
    Scene(Output, String),
    Audio(u16, Field, Mode),
}

enum Edit {
    Open(Option<String>),
    Add(Option<String>, Part),
    Remove(String, Part),
}

impl Part {
    fn all(game: &Game) -> Vec<Self> {
        let mut parts: Vec<_> = game
            .keyboard_inputs()
            .cloned()
            .map(|k| Self::Input(k, false))
            .chain(game.mouse.iter().cloned().map(|k| Self::Input(k, true)))
            .chain(
                game.devices
                    .iter()
                    .map(|(&model, key)| Self::Slot(model, key.clone())),
            )
            .chain(
                game.profile_lighting
                    .iter()
                    .map(|(&target, name)| Self::Lighting(target, name.clone())),
            )
            .chain(
                game.scenes
                    .iter()
                    .map(|(&target, name)| Self::Scene(target, name.clone())),
            )
            .collect();
        for (&model, fields) in &game.audio {
            for field in Field::ALL {
                if let Some(mode) = fields.get(field) {
                    parts.push(Self::Audio(model, field, mode.clone()));
                }
            }
        }
        parts
    }

    fn label(&self, game: &Game, library: &Library) -> String {
        match self {
            Self::Input(key, _) => format!(
                "{} · {} · {}",
                device_name(key.model),
                tr("Local profiles"),
                key.profile
            ),
            Self::Slot(model, slot) => format!(
                "{} · {}",
                trf!("{0} · Slot {1}", device_name(*model), slot.id),
                bank_name(game, library, *model).unwrap_or(&slot.label)
            ),
            Self::Lighting(target, name) => {
                trf!("{0} lighting · {1}", studio::output_name(*target), name)
            }
            Self::Scene(target, name) => format!(
                "{} · {}",
                studio::output_name(*target),
                trf!("Scene · {0}", name)
            ),
            Self::Audio(model, field, mode) => format!(
                "{} · {} · {}",
                device_name(*model),
                tr(field.column()),
                tr(mode.label())
            ),
        }
    }

    fn can_add(&self, game: &Game) -> bool {
        !game.removed
            && match self {
                Self::Input(key, mouse) => {
                    !game.devices.contains_key(&key.model)
                        && !game.local_inputs().any(|k| k.model == key.model)
                        && (!mouse || game.mouse.is_none())
                }
                Self::Slot(model, _) => {
                    !game.devices.contains_key(model)
                        && !game.local_inputs().any(|k| k.model == *model)
                }
                Self::Lighting(target, _) => {
                    !game.profile_lighting.contains_key(target) && !game.scenes.contains_key(target)
                }
                Self::Scene(..) | Self::Audio(..) => false,
            }
    }

    // This is only a draft. Never add a second field by implication.
    fn add(&self, game: &mut Game) -> bool {
        if !self.can_add(game) {
            return false;
        }
        match self {
            Self::Input(key, true) => game.mouse = Some(key.clone()),
            Self::Input(key, false) if game.keyboard.is_none() => game.keyboard = Some(key.clone()),
            Self::Input(key, false) => game.additional_keyboards.push(key.clone()),
            Self::Slot(model, slot) => {
                game.devices.insert(*model, slot.clone());
            }
            Self::Lighting(target, name) => {
                game.profile_lighting.insert(*target, name.clone());
            }
            Self::Scene(..) | Self::Audio(..) => return false,
        }
        true
    }

    fn remove(&self, game: &mut Game) -> bool {
        if game.removed || !Self::all(game).contains(self) {
            return false;
        }
        match self {
            Self::Input(_, true) => {
                game.mouse = None;
                game.local_dpi = false;
            }
            Self::Input(key, false) => {
                let remaining = game
                    .keyboard_inputs()
                    .filter(|k| *k != key)
                    .cloned()
                    .collect::<Vec<_>>();
                game.set_keyboards(remaining);
            }
            Self::Slot(model, _) => {
                game.direct_slots.remove(model);
                game.devices.remove(model);
            }
            Self::Lighting(target, _) => {
                game.profile_lighting.remove(target);
            }
            Self::Scene(target, _) => {
                game.scenes.remove(target);
            }
            Self::Audio(model, field, _) => {
                if let Some(set) = game.audio.get_mut(model) {
                    set.set(*field, None);
                    if set.empty() {
                        game.audio.remove(model);
                    }
                }
            }
        }
        true
    }
}

impl App {
    pub(in crate::ui) fn game_location(&self) -> Option<Browse> {
        matches!(self.page, Screen::Games | Screen::LinkedDevices).then(|| Browse {
            profile: self.games.profile.clone(),
            query: self.desk.game_filter.clone(),
            view: self.games.view,
            order: self.games.order,
        })
    }
    pub(in crate::ui) fn restore_game_location(&mut self, location: Option<Browse>) {
        self.leave_profile_games();
        if let Some(browse) = location {
            self.desk.game_filter = browse.query;
            self.games.profile = browse.profile;
            self.games.view = browse.view;
            self.games.order = browse.order;
        }
    }
    pub(in crate::ui) fn leave_profile_games(&mut self) {
        self.games.profile = None;
    }
    pub(in crate::ui) fn open_profile_games(&mut self, model: u16, source: Source, name: String) {
        self.go(Screen::LinkedDevices);
        if self.page == Screen::LinkedDevices {
            self.desk.game_filter.clear();
            self.games.profile = Some(Filter {
                model,
                source,
                name,
            });
        }
    }
    pub(in crate::ui) fn profile_games_current(&self) -> bool {
        self.page != Screen::LinkedDevices
            || self.games.profile.as_ref().is_none_or(|f| {
                !self.hardware.inventory_failed()
                    && Source::capture(self, f.model, f.source.endpoint) == f.source
            })
    }
    pub(in crate::ui) fn profile_games_active(&self) -> bool {
        self.page == Screen::LinkedDevices && self.games.profile.is_some()
    }
    pub(in crate::ui) fn show_game_link(&self, id: &str, game: &Game) -> bool {
        if self.page != Screen::LinkedDevices {
            return true;
        }
        let query = self.desk.game_filter.trim().to_lowercase();
        self.games
            .profile
            .as_ref()
            .is_none_or(|f| profile_linked(game, &self.library, f.model, &f.name))
            && (query.is_empty()
                || id.to_lowercase().contains(&query)
                || game.title.to_lowercase().contains(&query))
    }
    fn device_programs(&self, view: gallery::View) -> Vec<String> {
        let games = self.game_links();
        let mut rows = self.games.tiles_in(view, games, "", &self.desk.game_filter);
        rows.retain(|id| self.show_game_link(id, &games[id]));
        rows
    }
    fn additions(&self, filter: &Filter) -> Vec<Part> {
        let mut result = Vec::new();
        for mouse in [false, true] {
            if let Some(key) = self
                .linkable_keys(mouse)
                .into_iter()
                .find(|k| k.model == filter.model && k.profile == filter.name)
            {
                result.push(Part::Input(key, mouse));
            }
        }
        for choice in self.game_choices() {
            if choice.model == filter.model
                && choice.name == filter.name
                && choice.pid == filter.source.endpoint
            {
                result.push(Part::Slot(choice.model, choice.slot));
            }
        }
        let target = Output::model(filter.model);
        if self.lighting_profile(target, &filter.name).is_some() {
            result.push(Part::Lighting(target, filter.name.clone()));
        }
        result
    }

    fn edit_part(&mut self, action: Edit) {
        if !self.profile_games_current() {
            return;
        }
        match action {
            Edit::Open(id) => self.edit_game(id),
            Edit::Add(id, part) => {
                self.edit_game(id);
                part.add(&mut self.games.draft.rule);
            }
            Edit::Remove(id, part) => {
                let mut games = self.game_links().clone();
                if let Some(game) = games.get_mut(&id)
                    && part.remove(game)
                    && game.valid(&id)
                {
                    self.save_game_links(games);
                }
            }
        }
    }

    fn link_picker(&self, ui: &mut Ui, filter: &Filter) -> Option<Edit> {
        let options = self.additions(filter);
        if options.is_empty() {
            return None;
        }
        let mut edit = None;
        ComboBox::from_id_salt("profile-games-picker")
            .selected_text(tr("Link Games"))
            .width(ui.available_width().min(340.))
            .truncate()
            .show_ui(ui, |ui| {
                let mut target = |id: Option<&str>, game: &Game| {
                    for part in &options {
                        if !part.can_add(game) {
                            continue;
                        }
                        let name = id.map_or_else(|| tr("Add game or program"), |n| game.title(n));
                        let text = format!("{name} · {}", part.label(game, &self.library));
                        let response = ui.selectable_label(false, text);
                        let response = if let Some(id) = id {
                            response.on_hover_text(game.executable(id))
                        } else {
                            response
                        };
                        if response.clicked() {
                            edit = Some(Edit::Add(id.map(str::to_owned), part.clone()));
                        }
                    }
                };
                target(None, &Game::new_link());
                let games = self.game_links();
                for id in self
                    .games
                    .tiles_in(gallery::View::All, games, "", &self.desk.game_filter)
                {
                    target(Some(&id), &games[&id]);
                }
            });
        edit
    }

    pub(in crate::ui) fn linked_devices(&mut self, ui: &mut Ui) {
        let mut action = None;
        let current = self.profile_games_current();
        if let Some(filter) = self.games.profile.clone() {
            let mut clear = false;
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{} · {}", device_name(filter.model), filter.name))
                            .strong(),
                    );
                    clear = small(ui, tr("All games")).clicked();
                });
                if current {
                    action = self.link_picker(ui, &filter);
                } else {
                    caption(
                        ui,
                        tr("The selected device changed. Refresh the device list."),
                    );
                }
            });
            if clear {
                self.remember_location();
                self.leave_profile_games();
                self.desk.game_filter.clear();
                return;
            }
        }
        self.linked_key_panel(ui);
        let rows = rows::Rows::new(self, current);
        card(ui, |ui| {
            heading(ui, tr("Linked profiles"));
            if self.games.monitor.failed {
                caption(ui, tr("Program detection unavailable. Links are paused."));
            }
            let mut empty = true;
            for view in [gallery::View::All, gallery::View::Removed] {
                let ids = self.device_programs(view);
                if ids.is_empty() {
                    continue;
                }
                empty = false;
                if view == gallery::View::Removed {
                    ui.separator();
                    heading(ui, tr("Removed games"));
                    caption(
                        ui,
                        tr("Removed games keep their links paused until you restore them."),
                    );
                }
                for id in ids {
                    if let Some(edit) = rows.draw(ui, &id) {
                        action = Some(edit);
                    }
                }
            }
            if empty {
                caption(ui, tr("No matching games."));
            }
            if current && command(ui, tr("Add game or program")).clicked() {
                action = Some(Edit::Open(None));
            }
        });
        if let Some(action) = action {
            self.edit_part(action);
        }
    }
}

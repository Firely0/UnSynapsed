//! Browse the same associations counted by the profile menu. A direct slot,
//! audio preset or scene can be a sibling, but it has no local profile name.
use super::slots::bank_name;
use super::*;
use crate::{
    catalog::{
        game_audio::{Field, Mode},
        units::Unit,
    },
    games::LocalKeys,
    studio::Output,
};

mod cards;
pub(super) use cards::BrowserState;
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

    fn for_card(app: &App, model: u16, pid: u16) -> Self {
        // The dock contributes both its own endpoint and a logical mouse
        // for artwork. Only the mouse should follow the paired slot.
        let endpoint = app.hardware.dock_route(pid).map_or(pid, |r| r.id);
        Self::capture(app, model, endpoint)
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
pub(super) enum Part {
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

    pub(super) fn can_add(&self, game: &Game) -> bool {
        !game.removed
            && match self {
                Self::Input(key, mouse) => {
                    !game.devices.contains_key(&key.device_model())
                        && !game.uses_local_device(key.device_model())
                        && (!mouse || game.mouse.is_none())
                }
                Self::Slot(model, _) => {
                    !game.devices.contains_key(model) && !game.uses_local_device(*model)
                }
                Self::Lighting(target, _) => {
                    !game.profile_lighting.contains_key(target) && !game.scenes.contains_key(target)
                }
                Self::Scene(..) | Self::Audio(..) => false,
            }
    }

    // This is only a draft. Never add a second field by implication.
    pub(super) fn add(&self, game: &mut Game) -> bool {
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

/// One profile selector per device. The input/bank association takes
/// precedence over independent lighting, audio and Studio associations.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ProfileLink {
    None,
    Selected,
    Other(String),
}

fn profile_status(status: &str, state: &ProfileLink, selected: Option<&str>) -> String {
    let name = match state {
        ProfileLink::Selected => selected,
        ProfileLink::Other(name) => Some(name.as_str()),
        ProfileLink::None => None,
    };
    match name {
        Some(name) => format!("{status} · {name}"),
        None => status.to_owned(),
    }
}

/// Fit a cover and two independently measured text rows, including padding
/// and the actual UI item spacing. Never reserve space for a hidden third line.
fn profile_tile_height(
    cover_height: f32,
    title_height: f32,
    status_height: f32,
    spacing: f32,
) -> f32 {
    cover_height + title_height + status_height + spacing + 20.
}

fn profile_state(game: &Game, library: &Library, model: u16, name: &str) -> ProfileLink {
    let current = game
        .local_inputs()
        .find(|k| k.device_model() == model)
        .map(|k| k.profile.as_str())
        .or_else(|| bank_name(game, library, model))
        .or_else(|| game.devices.get(&model).map(|slot| slot.label.as_str()))
        .or_else(|| {
            game.profile_lighting
                .get(&Output::model(model))
                .map(String::as_str)
        });
    match current {
        None => ProfileLink::None,
        Some(current)
            if current == name
                && (game.uses_local_device(model)
                    || !game.devices.contains_key(&model)
                    || bank_name(game, library, model).is_some()) =>
        {
            ProfileLink::Selected
        }
        Some(current) => ProfileLink::Other(current.into()),
    }
}

fn linked_model(game: &Game, model: u16) -> bool {
    let target = Output::model(model);
    !game.removed
        && (game.uses_local_device(model)
            || game.devices.contains_key(&model)
            || game.audio.contains_key(&model)
            || game.profile_lighting.contains_key(&target)
            || game.scenes.contains_key(&target))
}

// Update only the selected device's primary association. Independent lighting
// is never implicitly changed by a Local/Onboard edit.
fn toggle_profile(game: &mut Game, library: &Library, filter: &Filter, options: &[Part]) -> bool {
    if game.removed {
        return false;
    }
    let model = filter.model;
    let target = Output::model(model);
    let local = game
        .local_inputs()
        .find(|k| k.device_model() == model)
        .cloned();
    let bank = game.devices.get(&model).cloned();
    let light = game.profile_lighting.get(&target).cloned();
    let state = profile_state(game, library, model, &filter.name);
    let old = if let Some(key) = local {
        Some(Part::Input(key.clone(), game.mouse.as_ref() == Some(&key)))
    } else if let Some(slot) = bank {
        Some(Part::Slot(model, slot))
    } else {
        light.map(|name| Part::Lighting(target, name))
    };
    if state == ProfileLink::Selected {
        return old.is_some_and(|part| part.remove(game));
    }
    // Prefer the existing association type; otherwise choose a supported
    // local profile, named bank, or lighting-only profile, in that order.
    let same_kind = |part: &&Part| match (&old, *part) {
        (Some(Part::Input(_, a)), Part::Input(_, b)) => a == b,
        (Some(Part::Slot(..)), Part::Slot(..)) => true,
        (Some(Part::Lighting(..)), Part::Lighting(..)) => true,
        _ => false,
    };
    let Some(next) = options.iter().find(same_kind).or_else(|| options.first()) else {
        return false;
    };
    let mut draft = game.clone();
    if let (Some(Part::Input(previous, mouse)), Part::Input(next, next_mouse)) = (&old, next)
        && mouse == next_mouse
    {
        if *mouse {
            draft.mouse = Some(next.clone());
        } else {
            let rows = draft
                .keyboard_inputs()
                .map(|key| {
                    if key == previous {
                        next.clone()
                    } else {
                        key.clone()
                    }
                })
                .collect::<Vec<_>>();
            draft.set_keyboards(rows);
        }
        *game = draft;
        return true;
    }
    if let Some(old) = old {
        // If lighting was independently selected, adding an input/bank must
        // not remove it. A lighting-only change must not replace an input.
        let old_is_light = matches!(&old, Part::Lighting(..));
        let new_is_light = matches!(next, Part::Lighting(..));
        if (!old_is_light && new_is_light)
            || ((new_is_light || !old_is_light) && !old.remove(&mut draft))
        {
            return false;
        }
    }
    if !next.add(&mut draft) {
        return false;
    }
    *game = draft;
    true
}

pub(super) struct ProfilePick {
    filter: Filter,
    part: Part,
    install: crate::games::installed::Install,
    path: String,
    files: Browser,
    cover: covers::Draft,
    error: String,
}
impl ProfilePick {
    fn new(
        ctx: &Context,
        filter: Filter,
        part: Part,
        install: crate::games::installed::Install,
    ) -> Self {
        let path = install
            .executable
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let mut files = Browser::default();
        if path.is_empty() {
            files.programs_in(install.folder.clone());
        }
        let mut cover = covers::Draft::default();
        if let Some(path) = &install.cover {
            cover.choose(ctx, path.clone());
        }
        Self {
            filter,
            part,
            install,
            path,
            files,
            cover,
            error: String::new(),
        }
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
            self.games.gallery_loaded = true;
            self.desk.game_filter = browse.query;
            self.games.profile = browse.profile;
            self.games.view = browse.view;
            self.games.order = browse.order;
        }
    }
    pub(in crate::ui) fn leave_profile_games(&mut self) {
        self.games.profile = None;
        self.games.device_browser = None;
    }
    pub(in crate::ui) fn open_profile_games(&mut self, model: u16, source: Source, name: String) {
        self.go(Screen::LinkedDevices);
        if self.page == Screen::LinkedDevices {
            self.desk.game_filter.clear();
            self.games.device_browser = None;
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
            let keys = self.linkable_keys(mouse);
            let mut matching = keys
                .into_iter()
                .filter(|k| k.model == filter.model && k.profile == filter.name);
            if let Some(key) = matching.next()
                && matching.next().is_none()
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

    fn source_current(&self, filter: &Filter) -> bool {
        filter.source.confirmed()
            && !self.hardware.inventory_failed()
            && self.hardware.connected.contains(&filter.source.endpoint)
            && (filter.source.child.is_none()
                || self.hardware.radios.contains_key(&filter.source.endpoint)
                || self
                    .hardware
                    .dock_route(filter.model)
                    .is_some_and(|r| r.id == filter.source.endpoint))
            && filter.source.unit.is_some_and(|unit| {
                self.hardware
                    .connected
                    .iter()
                    .filter(|&&pid| pid == unit.pid)
                    .count()
                    == 1
            })
            && Source::capture(self, filter.model, filter.source.endpoint) == filter.source
    }

    fn save_profile_toggle(&mut self, filter: &Filter, id: &str) -> bool {
        if !self.source_current(filter) || self.closing || self.stopped {
            return false;
        }
        let mut games = self.game_links().clone();
        let Some(game) = games.get_mut(id) else {
            return false;
        };
        let options = self.additions(filter);
        if !toggle_profile(game, &self.library, filter, &options) {
            return false;
        }
        if game.local_inputs().next().is_some() && game.program.is_none() {
            self.info("Choose the program file before linking a local input profile.");
            return false;
        }
        if !game.valid(id)
            || (game.uses_local_device(filter.model) && game.devices.contains_key(&filter.model))
        {
            return false;
        }
        self.save_game_links(games)
    }

    fn save_discovered_profile(&mut self, pick: &ProfilePick) -> Result<(), String> {
        if !self.source_current(&pick.filter) {
            return Err("The selected device changed. Refresh the device list.".into());
        }
        if !self.additions(&pick.filter).contains(&pick.part) {
            return Err("This suggestion changed. Open it again.".into());
        }
        let install = &pick.install;
        let discovery_id = install.discovery_id();
        if !self
            .games
            .discovery
            .visible(self.game_links(), self.hidden_discoveries(), "", None)
            .into_iter()
            .any(|index| &self.games.discovery.games[index] == install)
        {
            return Err("This installation changed. Scan again or choose a program file.".into());
        }
        let mut game = Game::new_link();
        game.title = install.title.clone();
        game.discovery_id = Some(discovery_id);
        game.category = Some(gallery::discovery_category(install));
        let mut games = self.game_links().clone();
        let id = game
            .target(&pick.path)
            .and_then(|name| game.unique_key(&name, &games))
            .map_err(|err| err.to_string())?;
        let Some(program) = game.program.as_ref() else {
            return Err("Choose a game executable.".into());
        };
        if let crate::games::installed::Identity::Windows(package) = &install.identity {
            if !package.identifies(program) {
                return Err(
                    "This installation changed. Scan again or choose a program file.".into(),
                );
            }
            game.package = Some(package.clone());
        }
        if games.len() >= 512 || !pick.part.add(&mut game) || !game.valid(&id) {
            return Err("Choose a unique program name, including removed games. The library holds 512 programs.".into());
        }
        pick.cover.save(&mut game).map_err(|err| err.to_string())?;
        games.insert(id, game);
        if !self.save_game_links(games) {
            return Err("This suggestion changed. Open it again.".into());
        }
        Ok(())
    }

    fn device_gallery(&mut self, ui: &mut Ui) -> f32 {
        ui.add_space(12.);
        let mut devices: Vec<(u16, &crate::catalog::Product, Source)> = Vec::new();
        for pid in self.hardware.connected_models() {
            let Some(product) = PRODUCTS.get(&pid) else {
                continue;
            };
            let model = if product.dedicated() && product.model != DOCK {
                WIRED
            } else {
                product.model
            };
            let source = Source::for_card(self, model, pid);
            let endpoint = source.endpoint;
            if let Some(card) = devices.iter_mut().find(|(m, _, _)| *m == model) {
                let preferred = if product.dedicated() {
                    self.pid == endpoint
                } else {
                    self.hardware.profile_connection(model) == Some(endpoint)
                };
                if preferred && source.confirmed() {
                    *card = (model, product, source);
                }
            } else {
                devices.push((model, product, source));
            }
        }
        devices.sort_by_key(|(_, product, _)| product.name);
        if devices.is_empty() {
            caption(
                ui,
                tr("Connect a supported device with multiple onboard profiles to see its slots."),
            );
        }
        let gap = 12.;
        let (columns, tile, extent) = device_grid_geometry(ui.available_width(), devices.len());
        for row in devices.chunks(columns) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.add_space(12.);
                for &(model, product, source) in row {
                    let (rect, _) = ui.allocate_exact_size(vec2(tile, 174.), Sense::hover());
                    let response = hit(ui, rect, ("linked-device-tile", model, source));
                    ui.painter().rect_filled(rect, 4, PANEL);
                    let count = self
                        .game_links()
                        .values()
                        .filter(|game| linked_model(game, model))
                        .count();
                    if count != 0 && source.confirmed() && !self.hardware.inventory_failed() {
                        border(ui, rect, 4, GREEN);
                    } else if response.hovered() {
                        border(ui, rect, 4, SOFT);
                    }
                    let image =
                        Rect::from_min_max(rect.min + vec2(12., 8.), rect.max - vec2(12., 58.));
                    if !self.photos.draw(ui, product.model, image) {
                        self.artwork
                            .device_symbol(ui, product.family, image.center(), 64.);
                    }
                    let mut content = child(
                        ui,
                        Rect::from_min_max(rect.min + vec2(8., 118.), rect.max - vec2(8., 4.)),
                        ("linked-device-card", model),
                    );
                    content.vertical_centered(|ui| {
                        ui.add(Label::new(product.name).truncate());
                        if count != 0 {
                            caption(ui, format!("{} · {count}", tr("Linked Games")));
                        }
                    });
                    if response.on_hover_text(product.name).clicked()
                        && self.profile_games_current()
                    {
                        self.games.device_browser = Some(BrowserState::open(self, model, source));
                    }
                }
            });
            ui.add_space(gap);
        }
        if let Some(mut browser) = self.games.device_browser.take()
            && self.profile_games_current()
            && !self.hardware.inventory_failed()
            && devices
                .iter()
                .any(|(model, _, source)| browser.matches(*model, *source))
            && browser.show(self, ui.ctx())
        {
            self.games.device_browser = Some(browser);
        }
        extent
    }

    pub(in crate::ui) fn linked_devices(&mut self, ui: &mut Ui) {
        let current = self.profile_games_current();
        ui.add_enabled_ui(current, |ui| self.game_gallery_menus(ui));
        let extent = self.device_gallery(ui);
        let mut action = None;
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
        self.linked_key_panel_at(ui, 12., (ui.available_width() - 24.).max(1.));
        if !self.profile_games_active() {
            self.linked_device_polling(
                ui,
                extent.max(480.).min((ui.available_width() - 24.).max(1.)),
            );
        }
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

fn device_grid_geometry(available: f32, count: usize) -> (usize, f32, f32) {
    let gap = 12.;
    let width = (available - 24.).max(1.);
    let columns = ((width + gap) / (200. + gap)).floor().max(1.) as usize;
    let tile = ((width - gap * (columns - 1) as f32) / columns as f32).clamp(1., 240.);
    let occupied = count.clamp(1, columns);
    let extent = tile * occupied as f32 + gap * (occupied - 1) as f32;
    // With no cards, retain a useful but bounded width for the polling panel.
    (
        columns,
        tile,
        if count == 0 { width.min(720.) } else { extent },
    )
}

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
    install: crate::games::installed::Install,
    path: String,
    files: Browser,
    cover: covers::Draft,
    error: String,
}
impl ProfilePick {
    fn new(ctx: &Context, filter: Filter, install: crate::games::installed::Install) -> Self {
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
            self.desk.game_filter = browse.query;
            self.games.profile = browse.profile;
            self.games.view = browse.view;
            self.games.order = browse.order;
        }
    }
    pub(in crate::ui) fn leave_profile_games(&mut self) {
        self.games.profile = None;
        self.games.profile_pick = None;
        self.games.device_gallery_selection = None;
    }
    pub(in crate::ui) fn open_profile_games(&mut self, model: u16, source: Source, name: String) {
        self.go(Screen::LinkedDevices);
        if self.page == Screen::LinkedDevices {
            self.desk.game_filter.clear();
            self.games.device_gallery_selection = None;
            self.games.profile_pick = None;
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
                .filter(|k| k.device_model() == filter.model && k.profile == filter.name);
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

    fn source_current(&self, filter: &Filter) -> bool {
        filter.source.confirmed()
            && !self.hardware.inventory_failed()
            && self
                .hardware
                .connected_models()
                .contains(&filter.source.endpoint)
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
        if !self.source_current(filter) {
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
        game.category = Some(
            if matches!(
                &install.identity,
                crate::games::installed::Identity::Windows(_)
            ) {
                Category::Program
            } else {
                Category::Game
            },
        );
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
        if games.len() >= 512
            || !toggle_profile(
                &mut game,
                &self.library,
                &pick.filter,
                &self.additions(&pick.filter),
            )
            || !game.valid(&id)
        {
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
        let selection = Id::new("linked-device-gallery-selection");
        let mut selected = self.games.device_gallery_selection;
        let from_profile = self
            .games
            .profile
            .as_ref()
            .filter(|f| selected != Some((f.model, f.source)))
            .cloned();
        if let Some(filter) = &self.games.profile {
            selected = Some((filter.model, filter.source));
        }
        let mut devices = Vec::new();
        for pid in self.hardware.connected_models() {
            let Some(product) = PRODUCTS.get(&pid) else {
                continue;
            };
            let model = if product.dedicated() && product.model != DOCK {
                WIRED
            } else {
                product.model
            };
            let source = Source::capture(self, model, pid);
            if !devices.iter().any(|(m, _, _)| *m == model) {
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
                    let (rect, response) = ui.allocate_exact_size(vec2(tile, 174.), Sense::click());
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
                    if response.on_hover_text(product.name).clicked() {
                        selected = Some((model, source));
                    }
                }
            });
            ui.add_space(gap);
        }
        let mut toggle = None;
        let mut discovered = None;
        let mut pick = self.games.profile_pick.take();
        if pick
            .as_ref()
            .is_some_and(|p| selected != Some((p.filter.model, p.filter.source)))
        {
            pick = None;
        }
        let mut save_pick = false;
        let mut cancel_pick = false;
        if let Some((model, source)) = selected {
            if self.hardware.inventory_failed()
                || Source::capture(self, model, source.endpoint) != source
                || (!devices.iter().any(|(m, _, s)| *m == model && *s == source)
                    && !self.games.profile.as_ref().is_some_and(|f| {
                        f.model == model && f.source == source && self.source_current(f)
                    }))
            {
                selected = None;
            } else {
                let profile_id = selection.with((model, source));
                let mut names = BTreeSet::new();
                for mouse in [false, true] {
                    names.extend(
                        self.linkable_keys(mouse)
                            .into_iter()
                            .filter(|k| k.device_model() == model)
                            .map(|k| k.profile),
                    );
                }
                names.extend(
                    self.game_choices()
                        .into_iter()
                        .filter(|c| {
                            c.model == model && c.pid == source.endpoint && !c.name.is_empty()
                        })
                        .map(|c| c.name),
                );
                let target = Output::model(model);
                for choice in lighting::choices(self, &Game::new_link()) {
                    if choice.target == target {
                        names.extend(choice.profiles);
                    }
                }
                let mut profile = from_profile
                    .as_ref()
                    .filter(|f| names.contains(&f.name))
                    .map(|f| f.name.clone())
                    .or_else(|| {
                        ui.ctx()
                            .data(|d| d.get_temp::<String>(profile_id))
                            .filter(|n| names.contains(n))
                    })
                    .or_else(|| names.iter().next().cloned());
                let preference_key = format!("linked_device_gallery_{model:04x}");
                let (mut view, mut order) = self
                    .game_gallery_preference(&preference_key)
                    .map(|(v, o)| {
                        (
                            gallery::View::from_label(&v),
                            gallery::Order::from_label(&o),
                        )
                    })
                    .unwrap_or_default();
                let previous = (view, order);
                let modal = Modal::new(Id::new("linked-device-gallery-dialog")).show(ui.ctx(), |ui| {
                    ui.set_width((ui.ctx().content_rect().width() - 72.).clamp(280., 1100.));
                    heading(ui, &format!("{} · {}", tr("Linked Games"), device_name(model)));
                    // Use separate rows on narrow windows rather than allowing the
                    // profile picker to squeeze the translated Order label.
                    let view_width = 150.;
                    let order_width = gallery::Order::width(ui) + 16.;
                    let filters_width = view_width + order_width
                        + text_width(ui, tr("Views"), 14.)
                        + text_width(ui, tr("Order"), 14.) + 72.;
                    let mut profile_picker = |ui: &mut Ui| {
                        ComboBox::from_id_salt("device-profile-choice")
                            .width(200_f32.min(ui.available_width().max(1.)))
                            .truncate()
                            .selected_text(profile.as_deref().unwrap_or(tr("Linked profiles")))
                            .show_ui(ui, |ui| {
                                for name in &names {
                                    ui.selectable_value(&mut profile, Some(name.clone()), name);
                                }
                            });
                    };
                    let mut filters = |ui: &mut Ui| {
                        let mut view_picker = |ui: &mut Ui| {
                            ui.label(tr("Views"));
                            ComboBox::from_id_salt("device-game-view")
                                .width(view_width.min((ui.available_width() - 8.).max(1.)))
                                .truncate()
                                .selected_text(tr(view.label()))
                                .show_ui(ui, |ui| {
                                    for v in [
                                        gallery::View::All,
                                        gallery::View::Linked,
                                        gallery::View::Unlinked,
                                        gallery::View::Removed,
                                    ] {
                                        ui.selectable_value(&mut view, v, tr(v.label()));
                                    }
                                });
                        };
                        let mut order_picker = |ui: &mut Ui| {
                            ui.label(tr("Order"));
                            ComboBox::from_id_salt("device-game-order")
                                .width(order_width.min((ui.available_width() - 8.).max(1.)))
                                .truncate()
                                .selected_text(tr(order.label()))
                                .show_ui(ui, |ui| {
                                    for value in [
                                        gallery::Order::Ascending,
                                        gallery::Order::Descending,
                                        gallery::Order::Recent,
                                        gallery::Order::Most,
                                    ] {
                                        ui.selectable_value(&mut order, value, tr(value.label()));
                                    }
                                })
                                .response.on_hover_text(tr(order.label()));
                        };
                        if ui.available_width() >= filters_width - 24. {
                            ui.horizontal(|ui| {
                                view_picker(ui);
                                order_picker(ui);
                            });
                        } else {
                            ui.horizontal(view_picker);
                            ui.horizontal(order_picker);
                        }
                    };
                    if ui.available_width() >= 224. + filters_width {
                        ui.horizontal(|ui| {
                            profile_picker(ui);
                            ui.add_space((ui.available_width() - filters_width).max(0.));
                            filters(ui);
                        });
                    } else {
                        profile_picker(ui);
                        filters(ui);
                    }
                    let filter = profile.as_ref().map(|name| Filter { model, source, name: name.clone() });
                    let options = filter.as_ref().map(|f| self.additions(f)).unwrap_or_default();
                    let writable = filter.as_ref().is_some_and(|f| self.source_current(f));
                    if !source.confirmed() {
                        caption(ui, tr("The selected device changed. Refresh the device list."));
                    }
                    let query_id = profile_id.with("search");
                    let mut query = ui.ctx().data(|d| d.get_temp::<String>(query_id)).unwrap_or_default();
                    ui.horizontal(|ui| {
                        let (r, response) = ui.allocate_exact_size(vec2(30., 27.), Sense::click());
                        if self.games.discovery.scanning() {
                            child(ui, r, "device-gallery-spinner").spinner();
                        } else {
                            self.artwork.symbol(ui, "refresh", r.center(), 18.);
                            if response.on_hover_text(tr("Refresh installed games")).clicked() {
                                self.refresh_game_discovery(ui.ctx());
                            }
                        }
                        ui.add(TextEdit::singleline(&mut query)
                            .hint_text(tr("Search"))
                            .desired_width(ui.available_width().clamp(80., 260.)));
                    });
                    ui.ctx().data_mut(|data| data.insert_temp(query_id, query.clone()));
                    let ids = self.games.tiles_in(if view == gallery::View::Removed { view } else { gallery::View::All }, self.game_links(), "", &query);
                    let ids: Vec<_> = ids.into_iter().filter(|id| {
                        let game = &self.game_links()[id];
                        let linked = filter.as_ref().map_or_else(|| linked_model(game, model), |f| profile_state(game, &self.library, model, &f.name) == ProfileLink::Selected);
                        match view {
                            gallery::View::Linked => linked,
                            gallery::View::Unlinked => !linked,
                            _ => true,
                        }
                    }).collect();
                    let detected = if matches!(view, gallery::View::All | gallery::View::Unlinked) {
                        self.games.discovery.visible(self.game_links(), self.hidden_discoveries(), &query, None)
                    } else { Vec::new() };
                    // One ordered collection for saved and discovered games.
                    let mut tiles: Vec<(Option<String>, Option<usize>)> = ids.into_iter().map(|id| (Some(id), None)).chain(detected.into_iter().map(|index| (None, Some(index)))).collect();
                    tiles.sort_by_cached_key(|(id, index)| {
                        if let Some(id) = id { self.game_links()[id].title(id).to_lowercase() }
                        else { self.games.discovery.games[index.unwrap()].title.to_lowercase() }
                    });
                    match order {
                        gallery::Order::Ascending => (),
                        gallery::Order::Descending => tiles.reverse(),
                        gallery::Order::Recent | gallery::Order::Most => tiles.sort_by_key(|(id, _)| {
                            std::cmp::Reverse(id.as_ref().and_then(|id| self.games.monitor.stats.get(id)).map_or(0, |stat| if order == gallery::Order::Recent { stat.0 } else { stat.1 }))
                        }),
                    }
                    if let Some(pending) = &mut pick {
                        if let Err(error) = pending.cover.poll(ui.ctx()) { pending.error = error.to_string(); }
                        card(ui, |ui| {
                            heading(ui, &pending.install.title);
                            caption(ui, &pending.filter.name);
                            file_browser::path_field(ui, &mut pending.path, tr("Choose a game executable."), ui.available_width());
                            if small(ui, tr("Browse…")).clicked() {
                                pending.files.toggle(Kind::Program, Some(&pending.install.folder));
                            }
                            if let Some(path) = pending.files.show(ui) {
                                pending.path = path.display().to_string();
                                pending.error.clear();
                            }
                            if !pending.error.is_empty() { ui.colored_label(Color32::LIGHT_RED, notice(&pending.error)); }
                            ui.horizontal_wrapped(|ui| {
                                save_pick = ui.add_enabled(!pending.cover.pending() && !pending.path.trim().is_empty(), Button::new(tr("Save"))).clicked();
                                if command(ui, tr("Cancel")).clicked() { cancel_pick = true; }
                            });
                        });
                        return;
                    }
                    let height = (ui.ctx().content_rect().height() - 220.).clamp(100., 520.);
                    ScrollArea::vertical().max_height(height).auto_shrink([false, true]).show(ui, |ui| {
                        let columns = ((ui.available_width() / 210.).floor() as usize).clamp(1, 5);
                        let gap = 12.;
                        let width = ((ui.available_width() - gap * (columns - 1) as f32) / columns as f32).max(1.);
                        let cover_height = (width - 10.).max(1.) / 1.91;
                        let title_height = ui.painter().layout_no_wrap(
                            "Ag".into(), FontId::proportional(14.), INK,
                        ).size().y;
                        let status_height = ui.painter().layout_no_wrap(
                            "Ag".into(), TextStyle::Body.resolve(ui.style()), SOFT,
                        ).size().y;
                        let tile_height = profile_tile_height(
                            cover_height, title_height, status_height, ui.spacing().item_spacing.y,
                        );
                        for row in tiles.chunks(columns) {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                for (id, index) in row {
                                    let game = id.as_ref().map(|id| self.game_links()[id].clone());
                                    let install = index.map(|i| self.games.discovery.games[i].clone());
                                    let linked = game.as_ref().is_some_and(|game| linked_model(game, model));
                                    let removed = game.as_ref().is_some_and(|game| game.removed);
                                    let availability = game.as_ref().map_or(super::availability::Availability::Present, |game| self.games.availability.status(game));
                                    let missing = availability == super::availability::Availability::Missing;
                                    let state = game.as_ref().zip(filter.as_ref()).map_or(ProfileLink::None, |(game, f)| profile_state(game, &self.library, model, &f.name));
                                    let (bounds, response) = ui.allocate_exact_size(vec2(width, tile_height), Sense::hover());
                                    ui.painter().rect_filled(bounds, 4, PANEL);
                                    let picture = Rect::from_min_size(bounds.min + vec2(5., 5.), vec2((width - 10.).max(1.), cover_height));
                                    if let Some(game) = &game {
                                        if let Some(texture) = game.cover.and_then(|key| self.games.covers.get(ui.ctx(), key)) {
                                            ui.painter().image(texture, picture, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
                                        } else if let Some(source) = self.games.discovery.source_for(id.as_ref().unwrap(), game).cloned() {
                                            self.discovery_picture(ui, picture, &source);
                                        } else if !gallery::discovery_art(ui, picture, &mut self.games.discovery.art, None, game.program.as_deref()) { self.artwork.symbol(ui, "games", picture.center(), 48.); }
                                    } else if let Some(install) = &install { self.discovery_picture(ui, picture, install); }
                                    if missing || removed { ui.painter().rect_filled(picture, 3, Color32::from_black_alpha(165)); }
                                    if linked && writable && !missing { border(ui, bounds, 4, GREEN); }
                                    let profile_title = match &state {
                                        ProfileLink::Other(name) => name.as_str(),
                                        ProfileLink::Selected => profile.as_deref().unwrap_or(tr("Linked")),
                                        ProfileLink::None => tr("None"),
                                    };
                                    let enabled = writable && !removed && filter.is_some()
                                        && if let Some(rule) = &game {
                                            let mut trial = rule.clone();
                                            (state == ProfileLink::Selected || !missing)
                                                && filter.as_ref().is_some_and(|f| toggle_profile(&mut trial, &self.library, f, &options))
                                                && (trial.program.is_some() || trial.local_inputs().next().is_none())
                                        } else { !options.is_empty() };
                                    let selector = Rect::from_min_size(picture.min + vec2(4., 4.), vec2(27., 27.));
                                    let mark = match &state {
                                        ProfileLink::None => gallery::LinkMark::Empty,
                                        ProfileLink::Selected => gallery::LinkMark::Checked,
                                        ProfileLink::Other(_) => gallery::LinkMark::Mixed,
                                    };
                                    let hint = if !enabled && game.as_ref().is_some_and(|g| g.program.is_none()) {
                                        tr("Choose the program file before linking a local input profile.")
                                    } else {
                                        profile_title
                                    };
                                    let click = gallery::link_mark(ui, selector, ("profile-checkbox", id, index), mark, enabled, hint);
                                    if click && let Some(filter) = &filter {
                                        if let Some(id) = id { toggle = Some((filter.clone(), id.clone())); }
                                        else if let Some(install) = &install { discovered = Some(ProfilePick::new(ui.ctx(), filter.clone(), install.clone())); }
                                    }
                                    let mut footer = child(ui, Rect::from_min_max(pos2(bounds.left()+8., picture.bottom()+5.), bounds.max-vec2(8.,4.)), ("device-game-footer", id, index));
                                    footer.vertical_centered(|ui| {
                                        let title = match (&game, id, &install) {
                                            (Some(game), Some(id), _) => game.title(id),
                                            (_, _, Some(install)) => install.title.as_str(),
                                            _ => "",
                                        };
                                        ui.add(Label::new(RichText::new(title).size(14.)).truncate()).on_hover_text(title);
                                        let status = if removed { tr("Paused") }
                                            else if missing { tr("Unavailable") }
                                            else if linked { tr("Linked") }
                                            else { tr(availability.label()) };
                                        let status = profile_status(status, &state, profile.as_deref());
                                        ui.add(Label::new(RichText::new(&status)
                                            .color(if linked && writable && !missing { GREEN } else { SOFT }))
                                            .truncate())
                                            .on_hover_text(status);
                                    });
                                    response.on_hover_text(game.as_ref().zip(id.as_ref()).map(|(g, id)| g.executable(id)).or_else(|| install.as_ref().map(|g| g.folder.display().to_string())).unwrap_or_default());
                                }
                            });
                            ui.add_space(gap);
                        }
                        if tiles.is_empty() { caption(ui, tr("No matching games.")); }

                    });
                    if command(ui, tr("Close")).clicked() { selected = None; }
                });
                ui.ctx()
                    .data_mut(|d| d.insert_temp(profile_id, profile.unwrap_or_default()));
                if previous != (view, order) {
                    self.save_game_gallery_preference(&preference_key, view.label(), order.label());
                }
                if modal.should_close() {
                    selected = None;
                }
            }
        }
        self.games.device_gallery_selection = selected;
        if selected.is_some()
            && let Some((filter, id)) = toggle
        {
            self.save_profile_toggle(&filter, &id);
        }
        if selected.is_some()
            && save_pick
            && let Some(pending) = &mut pick
        {
            match self.save_discovered_profile(pending) {
                Ok(()) => cancel_pick = true,
                Err(error) => pending.error = error,
            }
        }
        if selected.is_none() && self.games.profile.is_some() {
            self.leave_profile_games();
        }
        if selected.is_some() && !cancel_pick {
            self.games.profile_pick = discovered.or(pick);
        }
        extent
    }

    pub(in crate::ui) fn linked_devices(&mut self, ui: &mut Ui) -> f32 {
        if self.games.profile.is_none() {
            let extent = self.device_gallery(ui);
            self.linked_key_panel_at(ui, 12., extent);
            return extent;
        }
        let extent = self.device_gallery(ui);
        if self.games.profile.is_none() {
            return extent;
        }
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
                if !current {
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
                return extent;
            }
        }
        self.linked_key_panel_at(ui, 12., extent);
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
        });
        if let Some(action) = action {
            self.edit_part(action);
        }
        extent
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

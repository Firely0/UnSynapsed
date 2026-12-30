//! Profile actions belong to a particular editor, connection and selection.
//! A deferred click must not follow a physical slot switch or a replacement unit.
use super::names::Action;
use super::*;
use crate::ui::games::Source;
use crate::ui::navigation::Workspace;
mod reset;
mod status;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(in crate::ui) struct State {
    rename: Option<Rename>,
    reset: Option<Owner>,
    status: Option<status::Panel>,
    controls: Option<status::Observation>,
    dedicated: Option<status::MouseRead>,
}
impl State {
    pub(in crate::ui) fn busy(&self) -> bool {
        self.rename.is_some() || self.reset.is_some() || self.status.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Owner {
    group: Group,
    pid: u16,
    source: Source,
    slot_id: Option<u8>,
    slot: Option<Slot>,
    name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Add,
    Import,
    Games,
    Status,
    Rename,
    Duplicate,
    Export,
    Reset,
    Delete,
    Razer,
    More,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Request {
    owner: Owner,
    item: Item,
}

struct Rename {
    owner: Owner,
    text: String,
    focus: bool,
}

impl Group {
    pub(in crate::ui) fn model(self) -> u16 {
        match self {
            Self::Dedicated(Target::Mouse) => WIRED,
            Self::Dedicated(Target::Dock) => DOCK,
            Self::Dedicated(Target::V2) => NAGA_V2,
            Self::Catalog(model) => model,
        }
    }
    fn resettable(self) -> bool {
        match self {
            Self::Dedicated(target) => target == Target::Mouse,
            Self::Catalog(model) => PRODUCTS.get(&model).is_some_and(|p| {
                matches!(p.family, "Mouse" | "Keyboard" | "Keypad" | "Laptop") || model == 0x0566
            }),
        }
    }
    fn suggested(self, lib: &Library, source: Option<&str>) -> String {
        let Some(source) = source else {
            let mut name = "Default".to_owned();
            let mut i = 0;
            while self.name_taken(lib, &name, None)
                || matches!(self, Group::Catalog(m) if i == 0 && !lib.products.contains_key(&m))
            {
                i += 1;
                name = format!("Default {i}");
            }
            return name;
        };
        let base = source
            .strip_suffix(')')
            .and_then(|s| s.rsplit_once(" ("))
            .filter(|(base, n)| {
                !base.is_empty() && !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())
            })
            .map_or(source, |(base, _)| base);
        for i in 1usize.. {
            let suffix = format!(" ({i})");
            let mut name: String = base.chars().take(128 - suffix.len()).collect();
            name.push_str(&suffix);
            if !self.name_taken(lib, &name, None) {
                return name;
            }
        }
        unreachable!()
    }
}

impl Owner {
    fn current(&self, app: &App) -> bool {
        app.menu_owner(self.group, self.pid).as_ref() == Some(self)
    }
    fn delete_reason(&self, library: &Library) -> Option<String> {
        let (last, onboard) = match self.group {
            Group::Catalog(m) => {
                let set = library.products.get(&m)?;
                if let Some(reason) = crate::product::keymaps::in_use(set, &self.name) {
                    return Some(reason);
                }
                (
                    set.entries.len() < 2,
                    set.onboard.values().any(|n| n == &self.name)
                        || set
                            .keymaps
                            .values()
                            .any(|maps| maps.values().any(|n| n == &self.name)),
                )
            }
            Group::Dedicated(t) => (
                !library
                    .profiles
                    .iter()
                    .any(|p| p.target == t && p.name != self.name),
                t == Target::Mouse && library.onboard.values().any(|n| n == &self.name),
            ),
        };
        if last {
            Some(
                "Keep one profile for this device. Manage local copies under Settings > Profiles."
                    .into(),
            )
        } else if onboard {
            Some(
                "Linked to onboard memory. Remove the local copy under Settings > Profiles.".into(),
            )
        } else {
            None
        }
    }
    fn linked(&self, app: &App) -> usize {
        self.count_links(&app.library, app.game_links())
    }
    fn count_links(&self, library: &Library, games: &crate::games::Games) -> usize {
        let Some(m) = self.group.link_id() else {
            return 0;
        };
        games
            .values()
            .filter(|g| !g.removed && crate::ui::games::profile_linked(g, library, m, &self.name))
            .count()
    }
}

impl App {
    fn menu_owner(&self, group: Group, pid: u16) -> Option<Owner> {
        // A slot number can be read even when its label or identity cannot.
        let (name, endpoint, slot_id, slot) = match (group, self.page.group()) {
            (Group::Catalog(m), Workspace::Product)
                if self.product.opened(pid) && PRODUCTS.get(&pid)?.model == m =>
            {
                let name = self
                    .library
                    .products
                    .get(&m)
                    .map_or("Default", |s| s.selected.as_str());
                (
                    name,
                    pid,
                    self.active_catalog_slot(pid),
                    self.switching.identities.get(&pid).cloned(),
                )
            }
            (Group::Dedicated(Target::Mouse), Workspace::Mouse) if pid == WIRED => (
                self.profile_label(Target::Mouse),
                self.pid,
                self.online.then_some(self.snap.slot),
                self.current_mouse_slot(),
            ),
            (Group::Dedicated(Target::Dock), Workspace::Dock) if pid == DOCK => {
                (self.profile_label(Target::Dock), self.pid, None, None)
            }
            _ => return None,
        };
        Some(Owner {
            group,
            pid,
            source: Source::capture(self, group.editor_pid(), endpoint),
            slot_id,
            slot,
            name: name.into(),
        })
    }

    pub(in crate::ui) fn profile_menu_button(
        &mut self,
        ui: &mut Ui,
        c: Pos2,
        group: Group,
        pid: u16,
    ) {
        let response = hit(
            ui,
            Rect::from_center_size(c, Vec2::splat(28.)),
            ("profile-menu", pid),
        )
        .on_hover_text(tr("Profile options"));
        for x in [-6., 0., 6.] {
            ui.painter().circle_filled(
                c + vec2(x, 0.),
                2.,
                if response.hovered() { GREEN } else { INK },
            );
        }
        let Some(owner) = self.menu_owner(group, pid) else {
            return;
        };
        let id = response.id.with((
            &owner.name,
            owner.source,
            owner.slot_id,
            owner.slot.as_ref().map(|s| (s.id, &s.identity, &s.label)),
        ));
        let mut picked = None;
        Popup::menu(&response).id(id).width(198.).show(|ui| {
            ui.set_min_width(190.);
            ui.spacing_mut().interact_size.y = 29.;
            let saved = group.contains(&self.library, &owner.name);
            let implicit =
                matches!(group,Group::Catalog(m) if !self.library.products.contains_key(&m));
            let count = owner.linked(self);
            let reason = owner.delete_reason(&self.library);
            let mut button = |ui: &mut Ui, item: Item, title: &str, enabled: bool| {
                let r = ui.add_enabled(
                    enabled,
                    Button::new(title)
                        .wrap_mode(TextWrapMode::Extend)
                        .frame_when_inactive(false)
                        .min_size(vec2(ui.available_width(), 29.)),
                );
                if r.clicked() {
                    picked = Some(item);
                    ui.close();
                }
                r
            };
            button(ui, Item::Add, tr("Add"), true);
            button(ui, Item::Import, tr("Import"), true);
            ui.separator();
            let title = if group.link_id().is_none() {
                tr("Linked Games").into()
            } else if count == 0 {
                tr("Link Games").into()
            } else {
                trf!("Linked Games ({0})", count)
            };
            button(ui, Item::Games, &title, true);
            button(ui, Item::Status, tr("Profile status"), true);
            ui.separator();
            button(ui, Item::Rename, tr("Rename"), saved || implicit);
            button(ui, Item::Duplicate, tr("Duplicate"), saved || implicit);
            button(
                ui,
                Item::Export,
                tr("Export"),
                saved && self.can_export_profile(pid, &owner.name),
            );
            ui.separator();
            if group.resettable() {
                button(ui, Item::Reset, tr("Reset"), saved);
            }
            let delete = button(ui, Item::Delete, tr("Delete"), saved && reason.is_none());
            if let Some(why) = reason {
                delete.on_disabled_hover_text(notice(why));
            }
            ui.separator();
            if matches!(group, Group::Dedicated(_))
                || PRODUCTS
                    .get(&pid)
                    .is_some_and(crate::synapse::profiles::can_import)
            {
                button(
                    ui,
                    Item::Razer,
                    tr("Import Razer profiles…"),
                    self.load_error.is_none(),
                );
            }
            button(
                ui,
                Item::More,
                if matches!(group, Group::Catalog(_)) {
                    tr("Manage profiles…")
                } else {
                    tr("Device options…")
                },
                true,
            );
        });
        if let Some(item) = picked {
            let action = Request { owner, item };
            if item == Item::Status
                || !self.defer_assignment(assignment::Leave::ProfileAction(action.clone()))
            {
                self.profile_action(action);
            }
        }
    }

    pub(in crate::ui) fn profile_action(&mut self, action: Request) {
        let Request { owner, item } = action;
        if !owner.current(self) {
            self.info("The device or profile changed. Open the menu again.");
            return;
        }
        if item != Item::Status {
            if !self.save_profile_edits() {
                return;
            }
            self.close_binding();
        }
        let group = owner.group;
        let pid = owner.pid;
        match item {
            Item::Status => self.profile_menu.status = Some(status::Panel::new(self, owner)),
            Item::Add | Item::Duplicate => {
                let copy = item == Item::Duplicate;
                let name = group.suggested(&self.library, copy.then_some(owner.name.as_str()));
                let op = if copy { Action::Duplicate } else { Action::New };
                if let Err(e) = self.save_profile_name(group, op, &owner.name, &name, Some(pid)) {
                    self.info(format!("{e:#}"));
                } else if let Some(current) = self.menu_owner(group, pid)
                    && current.name == name
                {
                    self.profile_menu.rename = Some(Rename {
                        owner: current,
                        text: name,
                        focus: true,
                    });
                }
            }
            Item::Import => self.import_profile_file(pid),
            Item::Razer => match group {
                Group::Catalog(_) => self.import_source(imports::Source::Product(pid)),
                Group::Dedicated(_) => self.import_profiles(),
            },
            Item::Export => self.export_profile_file(pid, &owner.name),
            Item::Games if group.link_id().is_some() => {
                self.open_profile_games(group.editor_pid(), owner.source, owner.name);
            }
            Item::Games => {
                // The Bluetooth editor cannot add links for a dedicated
                // Naga profile just because the two names are equal.
                self.go(Screen::LinkedDevices);
                if self.page == Screen::LinkedDevices {
                    self.leave_profile_games();
                }
            }
            Item::Rename => {
                self.profile_menu.rename = Some(Rename {
                    text: owner.name.clone(),
                    owner,
                    focus: true,
                })
            }
            Item::Reset => self.profile_menu.reset = Some(owner),
            Item::Delete => {
                if let Some(reason) = owner.delete_reason(&self.library) {
                    self.info(reason);
                } else {
                    self.profile_removal = Some((group, owner.name));
                }
            }
            Item::More => match group {
                Group::Catalog(_) => self.manage_product_profiles(),
                Group::Dedicated(_) => self.desk.more = true,
            },
        }
    }

    pub(in crate::ui) fn rename_in_selector(
        &mut self,
        ui: &mut Ui,
        group: Group,
        pid: u16,
    ) -> bool {
        let Some(mut edit) = self.profile_menu.rename.take() else {
            return false;
        };
        if !edit.owner.current(self) || edit.owner.group != group || edit.owner.pid != pid {
            return false;
        }
        let id = ui.make_persistent_id(("rename", pid));
        let response = ui.add_sized(
            ui.available_size(),
            TextEdit::singleline(&mut edit.text).id(id).char_limit(128),
        );
        if edit.focus {
            edit.focus = false;
            response.request_focus();
            let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(text::CCursorRange::two(
                text::CCursor::new(0),
                text::CCursor::new(edit.text.chars().count()),
            )));
            state.store(ui.ctx(), id);
        } else if ui.input(|i| i.key_pressed(Key::Escape)) {
            response.surrender_focus();
            return true;
        } else if response.lost_focus() || ui.input(|i| i.key_pressed(Key::Enter)) {
            let name = edit.text.trim();
            if !name.is_empty()
                && name != edit.owner.name
                && self.save_profile_edits()
                && let Err(e) =
                    self.save_profile_name(group, Action::Rename, &edit.owner.name, name, Some(pid))
            {
                self.info(format!("{e:#}"));
            }
            return true;
        }
        self.profile_menu.rename = Some(edit);
        true
    }
}

//! The window strip follows the dashboard inventory, including devices
//! reached through a paired receiver. Keep an offline editor reachable
//! while it is open. Overflow never competes with the window buttons.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Default, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Layout {
    // Old builds saved a set. Only actual closes have a known order.
    recent: Vec<String>,
    order: Vec<String>,
}

impl Layout {
    pub(super) fn is_empty(&self) -> bool {
        self.recent.is_empty() && self.order.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Close,
    Reopen,
    Select(bool),
    Move(bool),
}

// Closing a window tab never disconnects a device or clears its editor.
// This state travels with the window, including while a second unit is active.
#[derive(Default, Clone)]
pub(in crate::ui) struct Visibility {
    pub(super) closed: BTreeSet<String>,
    pub(super) layout: Layout,
    changed: bool,
}

impl Visibility {
    pub(super) fn restore_all(&mut self) {
        self.changed |= !self.closed.is_empty();
        self.closed.clear();
        self.layout.recent.clear();
    }

    pub(super) fn custom_order(&self) -> bool {
        !self.layout.order.is_empty()
    }
    pub(super) fn reset_order(&mut self) {
        self.changed |= self.custom_order();
        self.layout.order.clear();
    }
    pub(in crate::ui) fn take_changes(&mut self) -> Option<Self> {
        std::mem::take(&mut self.changed).then(|| self.clone())
    }
    fn close(&mut self, key: String) {
        if self.closed.insert(key.clone()) {
            self.layout.recent.retain(|k| k != &key);
            self.layout.recent.push(key);
            self.changed = true;
        }
    }
    fn visible(&mut self, item: &Item) -> bool {
        let Some(key) = &item.key else { return true };
        if item.selected {
            // Opening from the dashboard, a shortcut, or history restores the tab.
            if self.closed.remove(key) {
                self.changed = true;
                self.layout.recent.retain(|k| k != key);
            }
            true
        } else {
            !self.closed.contains(key)
        }
    }

    fn arrange(&self, items: &mut [Item]) {
        // The dashboard stays first. Unknown or newly connected devices
        // keep their relative order after the last manually placed tab.
        if self.custom_order() {
            items.sort_by_key(|item| {
                item.key.as_ref().map(|key| {
                    self.layout
                        .order
                        .iter()
                        .position(|k| k == key)
                        .unwrap_or(usize::MAX)
                })
            });
        }
    }

    fn move_tab(&mut self, items: &[Item], index: usize, right: bool, all: &[Item]) {
        let Some(other) = (if right {
            index.checked_add(1)
        } else {
            index.checked_sub(1)
        })
        .and_then(|i| items.get(i)) else {
            return;
        };
        let (Some(key), Some(next)) = (&items[index].key, &other.key) else {
            return;
        };
        let order = &mut self.layout.order;
        for value in all.iter().filter_map(|item| item.key.as_ref()) {
            if !order.contains(value) {
                order.push(value.clone());
            }
        }
        if let (Some(a), Some(b)) = (
            order.iter().position(|k| k == key),
            order.iter().position(|k| k == next),
        ) {
            order.swap(a, b);
            self.changed = true;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Open {
    #[cfg(target_os = "linux")]
    Raptor(usize),
    Module(Screen),
    Device(u16),
    Physical(units::Destination),
}
struct Item {
    destination: Open,
    key: Option<String>,
    text: String,
    icon: &'static str,
    selected: bool,
    width: f32,
}
impl Item {
    fn module(page: Screen, name: &str, icon: &'static str, width: f32, selected: bool) -> Self {
        Self {
            destination: Open::Module(page),
            key: (page != Screen::Dashboard).then(|| format!("module-{}", page as usize)),
            text: name.into(),
            icon,
            selected,
            width,
        }
    }
    fn dedicated(page: Screen, name: &str, selected: bool) -> Self {
        let (icon, width) = if page == Screen::Pairing {
            ("usb", 176.)
        } else {
            ("mouse", 131.)
        };
        Self::module(page, &name.to_uppercase(), icon, width, selected)
    }
    fn device(pid: u16, selected: bool) -> Self {
        let p = &PRODUCTS[&pid];
        Self {
            destination: Open::Device(pid),
            key: Some(format!("device-{:04x}", p.model)),
            text: p.name.to_uppercase(),
            icon: p.family,
            selected,
            width: 0.,
        }
    }
    fn physical(unit: crate::catalog::units::Unit, pid: u16, text: String, selected: bool) -> Self {
        let mut item = Self::device(pid, selected);
        item.destination = Open::Physical(units::Destination::Device(unit, pid));
        item.key = Some(format!(
            "unit-{}-{:04x}",
            unit.folder(),
            PRODUCTS[&pid].model
        ));
        item.text = text;
        item
    }
    #[cfg(target_os = "linux")]
    fn stand(usb: &crate::catalog::display::Target, selected: bool) -> Self {
        let mut item = Self::device(crate::catalog::display::FAST, selected);
        item.key = Some(format!("stand-{}", usb.usb));
        item
    }
}

fn split(items: Vec<Item>, available: f32) -> (Vec<Item>, Vec<Item>) {
    const MORE: f32 = 42.;
    const COMPACT: f32 = 250.;
    let total = items.iter().map(|t| t.width.min(COMPACT) + 3.).sum::<f32>();
    let room = if total > available {
        (available - MORE).max(0.)
    } else {
        available
    };
    let limit = COMPACT.min((room - 3.).max(1.));
    // Reserve a visible place for the selected tab wherever it sits.
    let mut left = room
        - items
            .iter()
            .filter(|t| t.selected)
            .map(|t| t.width.min(limit) + 3.)
            .sum::<f32>();
    let mut visible = vec![];
    let mut hidden = vec![];
    for item in items {
        let needed = item.width.min(limit) + 3.;
        if item.selected || needed <= left {
            if !item.selected {
                left -= needed;
            }
            visible.push(item);
        } else {
            hidden.push(item);
        }
    }
    // Spend spare space on complete device names, without pushing a
    // second tab into overflow to make room for a long title.
    for item in &mut visible {
        let compact = item.width.min(limit);
        item.width = item.width.min(compact + left.max(0.));
        left -= item.width - compact;
    }
    (visible, hidden)
}

impl App {
    pub(in crate::ui) fn close_active_tab(&mut self, key: String) {
        if self.defer_assignment(assignment::Leave::CloseTab(key.clone())) {
            return;
        }
        self.go(Screen::Dashboard);
        if self.page == Screen::Dashboard || self.devices.returning_home() {
            self.desk.tabs.close(key);
        }
    }

    fn all_window_items(&self) -> Vec<Item> {
        let group = self.page.group();
        let mut items = vec![
            Item::module(
                Screen::Dashboard,
                crate::APP_NAME,
                "home",
                132.,
                group == Workspace::Dashboard,
            ),
            Item::module(
                Screen::GamerRoom,
                tr("STUDIO"),
                "studio",
                104.,
                group == Workspace::Studio,
            ),
            Item::module(
                Screen::Macro,
                tr("MACRO"),
                "macro",
                97.,
                group == Workspace::Macros,
            ),
            Item::module(
                Screen::Games,
                tr("LINKED GAMES"),
                "games",
                144.,
                group == Workspace::Games,
            ),
            Item::module(
                Screen::Settings,
                tr("SETTINGS"),
                "gear",
                112.,
                group == Workspace::Settings,
            ),
        ];
        let active = self
            .product
            .position()
            .filter(|_| group == Workspace::Product)
            .map(|v| v.pid);
        for card in &self.devices.cards {
            let selected = self.devices.current.is_some_and(|(u, _)| u == card.unit)
                && (active == Some(card.pid)
                    || Screen::dedicated(card.pid).is_some_and(|screen| screen.group() == group));
            items.push(Item::physical(card.unit, card.pid, card.title(), selected));
        }
        let tiles = if self.devices.current.is_some() {
            self.devices
                .primary
                .iter()
                .map(|&pid| Tile::Product(pid, None))
                .collect()
        } else {
            device_tiles(&self.hardware)
        };
        for tile in tiles {
            let pid = match tile {
                #[cfg(target_os = "linux")]
                Tile::Raptor(index) => {
                    let pid = crate::catalog::display::FAST;
                    let usb = &self.hardware.raptors.usb[index];
                    let selected =
                        active == Some(pid) && self.hardware.raptor.as_ref() == Some(usb);
                    let mut item = Item::stand(usb, selected);
                    item.destination = Open::Raptor(index);
                    item.text = raptor_title(index);
                    items.push(item);
                    continue;
                }
                Tile::Product(pid, _) => pid,
                Tile::Module(_) | Tile::Unit(..) => continue,
            };
            let Some(p) = PRODUCTS.get(&pid).filter(|p| p.variant != "Shared") else {
                continue;
            };
            if self.devices.current.is_some() {
                let mut item = Item::device(pid, false);
                if let Some(screen) = Screen::dedicated(pid) {
                    item.key = Some(format!("module-{}", screen as usize));
                }
                item.destination = Open::Physical(units::Destination::Primary(Some(pid)));
                items.push(item);
            } else if let Some(screen) = Screen::dedicated(pid) {
                items.push(Item::dedicated(screen, p.name, screen.group() == group));
            } else {
                let target = active
                    .filter(|id| PRODUCTS[id].model == p.model)
                    .unwrap_or(pid);
                #[cfg(target_os = "linux")]
                if target == crate::catalog::display::FAST
                    && let [usb] = self.hardware.raptors.usb.as_slice()
                {
                    items.push(Item::stand(usb, active == Some(target)));
                    continue;
                }
                items.push(Item::device(target, active == Some(target)));
            }
        }
        // Retain a tab for a disconnected device only while its editor is open.
        if !items.iter().any(|item| item.selected) {
            if let Some((unit, number)) = self.devices.current {
                // A disconnected unit loses its card but keeps its editor.
                // Never reopen or close the primary tab on its behalf.
                let pid = active
                    .or_else(|| {
                        (group == Workspace::Mouse)
                            .then(|| route(self.pid).model.cable())
                            .flatten()
                            .map(|c| c.pid)
                    })
                    .unwrap_or(unit.pid);
                let text = format!("{} ({number})", PRODUCTS[&pid].name.to_uppercase());
                // Keep the editor for the old connection until the user opens
                // the reconnected unit from the dashboard.
                let offline = Item::physical(unit, pid, text, true);
                items.retain(|item| item.key != offline.key);
                items.push(offline);
            } else if let Some(id) = active {
                items.push(Item::device(id, true));
            } else if group == Workspace::Dock {
                items.push(Item::dedicated(
                    Screen::Pairing,
                    self.profile_device_name(Target::Dock),
                    true,
                ));
            } else if group == Workspace::Mouse {
                items.push(Item::dedicated(
                    Screen::Customize,
                    self.profile_device_name(Target::Mouse),
                    true,
                ));
            }
        }
        self.desk.tabs.arrange(&mut items);
        items
    }

    fn window_items(&mut self) -> Vec<Item> {
        let mut items = self.all_window_items();
        let leaving = self.devices.returning_home();
        items.retain(|item| !(leaving && item.selected) && self.desk.tabs.visible(item));
        items
    }

    fn last_closed(&self) -> Option<Open> {
        if self.desk.tabs.layout.recent.is_empty() {
            return None;
        }
        let items = self.all_window_items();
        self.desk.tabs.layout.recent.iter().rev().find_map(|key| {
            items
                .iter()
                .find(|item| item.key.as_ref() == Some(key) && self.desk.tabs.closed.contains(key))
                .map(|item| item.destination)
        })
    }
    pub(super) fn can_reopen(&self) -> bool {
        self.last_closed().is_some()
    }
    pub(super) fn tab_command(&mut self, cmd: Command) {
        if cmd == Command::Reopen {
            // Visibility changes only once the destination actually opens.
            if let Some(open) = self.last_closed() {
                self.open_tab(open);
            }
            return;
        }
        let items = self.window_items();
        let Some(index) = items.iter().position(|item| item.selected) else {
            return;
        };
        match cmd {
            Command::Close => {
                if let Some(key) = &items[index].key {
                    self.close_active_tab(key.clone());
                }
            }
            Command::Select(forward) if items.len() > 1 => {
                let offset = if forward { 1 } else { items.len() - 1 };
                self.open_tab(items[(index + offset) % items.len()].destination);
            }
            Command::Move(right) => {
                let all = self.all_window_items();
                self.desk.tabs.move_tab(&items, index, right, &all);
            }
            _ => {}
        }
    }

    pub(super) fn workspace_tabs(&mut self, ui: &mut Ui, o: Pos2, w: f32) -> f32 {
        let mut items = self.window_items();
        let font = FontId::proportional(12.);
        for item in &mut items {
            let width = ui
                .painter()
                .layout_no_wrap(item.text.clone(), font.clone(), INK)
                .size()
                .x;
            let padding = if item.key.is_some() { 74. } else { 55. };
            item.width = item.width.max(width.ceil() + padding);
        }
        let mut x = 7.;
        let (visible, hidden) = split(items, (w - x - 182.).max(0.));
        let mut action = None;
        let mut closing = None;
        for item in visible {
            let b = rect(o, x, 6., item.width, 35.);
            let mut body = b;
            if item.key.is_some() {
                body.max.x = (b.right() - 26.).max(b.left());
            }
            // Keyboard traversal follows the visual order: open, then close.
            let response = hit(ui, body, ("tab", item.destination));
            response.widget_info(|| {
                WidgetInfo::selected(
                    WidgetType::SelectableLabel,
                    response.enabled(),
                    item.selected,
                    &item.text,
                )
            });
            let close = item.key.as_ref().map(|_| {
                hit(
                    ui,
                    Rect::from_min_max(body.right_top(), b.right_bottom()),
                    ("close-tab", item.destination),
                )
            });
            let hovering = response.hovered() || close.as_ref().is_some_and(Response::hovered);
            if item.selected {
                ui.painter().rect_filled(b, 5, GREEN);
                ui.painter()
                    .rect_filled(b.shrink2(vec2(0.7, 1.2)).translate(vec2(0., 0.3)), 5, BG);
                ui.painter()
                    .rect_filled(rect(o, x, 34., b.width(), 8.), 0, BG);
            } else if hovering {
                ui.painter().rect_filled(b, 5, PANEL);
            }
            let c = o + vec2(x + 23., 23.);
            match item.destination {
                #[cfg(target_os = "linux")]
                Open::Raptor(_) => self.artwork.device_symbol(ui, item.icon, c, 21.),
                Open::Device(_) | Open::Physical(_) => {
                    self.artwork.device_symbol(ui, item.icon, c, 21.)
                }
                Open::Module(_) => self.artwork.symbol(ui, item.icon, c, 21.),
            }
            let color = if response.hovered() { GREEN } else { INK };
            let title = input_line(ui, &item.text, 12., (body.width() - 47.).max(1.), color);
            let at = o + vec2(x + 43., 23. - title.size().y / 2.);
            ui.painter().with_clip_rect(body).galley(at, title, color);
            if let Some(close) = close {
                if hovering || close.has_focus() {
                    let c = close.rect.center() - vec2(1.5, 0.);
                    let color = if close.hovered() || close.has_focus() {
                        GREEN
                    } else {
                        SOFT
                    };
                    for y in [-4., 4.] {
                        let d = vec2(4., y);
                        ui.painter()
                            .line_segment([c - d, c + d], Stroke::new(1.35, color));
                    }
                }
                if close.clicked() || close.middle_clicked() || response.middle_clicked() {
                    closing = item.key.map(|key| (key, item.selected));
                }
                icon_button(close, &trf!("Close {0}", item.text));
            }
            if response.clicked() {
                action = Some(item.destination);
            }
            response.on_hover_text(if item.destination == Open::Module(Screen::Dashboard) {
                tr("UnSynapsed • Local dashboard").into()
            } else {
                item.text
            });
            x += item.width + 3.;
        }
        if !hidden.is_empty() {
            let mut menu = child(ui, rect(o, x, 6., 41., 35.), "overflow-products");
            menu.menu_button(RichText::new("•••").size(14.), |ui| {
                ui.set_max_width(420.);
                ScrollArea::vertical().max_height(396.).show(ui, |ui| {
                    for item in hidden {
                        ui.push_id(item.destination, |ui| {
                            ui.horizontal(|ui| {
                                let row = ui.selectable_label(false, &item.text);
                                if row.clicked() {
                                    action = Some(item.destination);
                                    ui.close();
                                }
                                if let Some(key) = item.key
                                    && (icon_button(
                                        ui.small_button("×"),
                                        &trf!("Close {0}", item.text),
                                    )
                                    .clicked()
                                        || row.middle_clicked())
                                {
                                    closing = Some((key, false));
                                    ui.close();
                                }
                            })
                        });
                    }
                });
            })
            .response
            .on_hover_text(tr("More tabs"));
            x += 42.;
        }
        if let Some((key, selected)) = closing {
            if selected {
                self.close_active_tab(key);
            } else {
                self.desk.tabs.close(key);
            }
            ui.ctx().request_repaint();
            return x;
        }
        if let Some(action) = action {
            self.open_tab(action);
        }
        x
    }
    fn open_tab(&mut self, action: Open) {
        match action {
            #[cfg(target_os = "linux")]
            Open::Raptor(index) => self.open_raptor(index),
            Open::Physical(dest) => self.change_device(dest),
            Open::Module(page) => self.go(page),
            Open::Device(pid) if self.page != Screen::Product || !self.product.opened(pid) => {
                self.open_product(pid)
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn workspace() -> App {
        let ctx = Context::default();
        App::workspace(&ctx)
    }
    #[test]
    fn reopening_follows_close_order_and_skips_missing_tabs_without_reassigning_them() {
        let mut app = workspace();
        let pid = 0x00c4;
        app.hardware.discovered(Ok(vec![pid]));
        for page in [Screen::Settings, Screen::Macro, Screen::Games] {
            app.go(page);
            app.tab_command(Command::Close);
            assert_eq!(app.page, Screen::Dashboard);
        }
        app.open_product(pid);
        app.tab_command(Command::Close);
        app.hardware.discovered(Ok(vec![0x46]));
        for page in [Screen::Games, Screen::Macro, Screen::Settings] {
            app.tab_command(Command::Reopen);
            assert_eq!(app.page, page);
            app.window_items();
        }
        assert!(!app.can_reopen());
        assert_eq!(app.desk.tabs.closed.len(), 1);
        app.hardware.discovered(Ok(vec![0x46, pid]));
        assert!(app.can_reopen());
        app.tab_command(Command::Reopen);
        assert!(app.product.opened(pid));
        app.window_items();
        assert!(app.desk.tabs.closed.is_empty());
        assert!(app.desk.tabs.layout.recent.is_empty());
    }

    #[test]
    fn tab_order_and_close_history_round_trip_while_home_stays_first() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = workspace();
        app.test_desktop(&dir);
        app.tab_command(Command::Select(true));
        assert_eq!(app.page, Screen::GamerRoom);
        app.tab_command(Command::Move(false));
        assert!(!app.desk.tabs.custom_order());
        app.tab_command(Command::Close);
        app.tab_command(Command::Select(true));
        assert_eq!(app.page, Screen::Macro);
        app.tab_command(Command::Move(true));
        app.tab_command(Command::Select(false));
        assert_eq!(app.page, Screen::Games);
        app.tab_command(Command::Close);
        app.tab_command(Command::Select(false));
        assert_eq!(app.page, Screen::Settings);
        app.tab_command(Command::Close);
        let state = app.desk.tabs.take_changes().unwrap();
        assert!(app.save_tab_visibility(state));
        let mut loaded = workspace();
        loaded.test_desktop(&dir);
        assert_eq!(loaded.window_items().len(), 2);
        for page in [Screen::Settings, Screen::Games] {
            loaded.tab_command(Command::Reopen);
            assert_eq!(loaded.page, page);
            loaded.window_items();
        }
        loaded.tab_command(Command::Select(true));
        assert_eq!(loaded.page, Screen::Macro);
        loaded.desk.tabs.reset_order();
        loaded.tab_command(Command::Select(false));
        assert_eq!(loaded.page, Screen::Dashboard);
        loaded.tab_command(Command::Close);
        assert_eq!(loaded.window_items().len(), 4);
    }
    #[test]
    fn keyboard_traversal_visits_the_tab_before_its_close_button() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let mut frame = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.workspace_tabs(ui, Pos2::ZERO, 1280.);
                },
            )
        };
        frame(vec![]);
        for label in [
            crate::APP_NAME.to_owned(),
            tr("STUDIO").to_owned(),
            trf!("Close {0}", tr("STUDIO")),
        ] {
            let key = |pressed| Event::Key {
                key: Key::Tab,
                physical_key: None,
                modifiers: Modifiers::NONE,
                pressed,
                repeat: false,
            };
            let out = frame(vec![key(true)]);
            assert!(
                out.platform_output
                    .events
                    .iter()
                    .any(|e| e.widget_info().label.as_ref() == Some(&label)),
                "{label} {:?}",
                out.platform_output.events
            );
            frame(vec![key(false)]);
        }
    }

    #[test]
    fn clicking_the_cross_hides_only_that_tab_and_reopening_it_is_remembered() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let mut frame = |events| {
            let mut close = Pos2::ZERO;
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1280., 600.)),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.workspace_tabs(ui, Pos2::ZERO, 1280.);
                    let id = |page| ui.id().with(("close-tab", Open::Module(page)));
                    assert!(ctx.read_response(id(Screen::Dashboard)).is_none());
                    if let Some(r) = ctx.read_response(id(Screen::Macro)) {
                        close = r.rect.center();
                    }
                },
            );
            close
        };
        let pos = frame(vec![]);
        assert_ne!(pos, Pos2::ZERO);
        frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        assert_eq!(app.page, Screen::Dashboard);
        let closed = app.desk.tabs.take_changes().unwrap();
        let mut restored = workspace();
        restored.desk.tabs = closed;
        assert_eq!(restored.window_items().len(), 4);
        assert!(restored.desk.tabs.take_changes().is_none());
        restored.go(Screen::Macro);
        assert_eq!(restored.window_items().len(), 5);
        assert!(restored.desk.tabs.take_changes().unwrap().closed.is_empty());
        restored.go(Screen::Dashboard);
        assert_eq!(restored.window_items().len(), 5);
    }

    #[test]
    fn closing_a_device_keeps_the_card_and_follows_the_model_across_transports() {
        let mut app = workspace();
        app.hardware.discovered(Ok(vec![0xc0]));
        app.open_product(0xc0);
        let active = app.window_items().into_iter().find(|i| i.selected).unwrap();
        app.close_active_tab(active.key.unwrap());
        assert_eq!(app.page, Screen::Dashboard);
        assert_eq!(device_pids(&app.hardware), [0xc0]);
        assert_eq!(app.window_items().len(), 5);
        app.hardware.discovered(Ok(vec![0xc1]));
        assert_eq!(app.window_items().len(), 5);
        app.open_product(0xc1);
        assert_eq!(app.window_items().len(), 6);
        assert!(app.desk.tabs.closed.is_empty());
    }

    #[test]
    fn closing_the_studio_keeps_its_view_and_back_opens_its_tab_again() {
        let mut app = workspace();
        app.go(Screen::GamerRoom);
        app.open_ambient_tab();
        let view = app.room_scroll_key();
        app.go(Screen::LightingScenes);
        let open = app.window_items().into_iter().find(|i| i.selected).unwrap();
        assert_eq!(open.destination, Open::Module(Screen::GamerRoom));
        assert_eq!(open.icon, "studio");
        let studio = |app: &mut App| {
            app.window_items()
                .iter()
                .any(|i| i.destination == open.destination)
        };
        app.tab_command(Command::Close);
        assert_eq!(app.page, Screen::Dashboard);
        assert!(!studio(&mut app));
        app.jump(false);
        assert_eq!(app.page, Screen::LightingScenes);
        assert!(studio(&mut app));
        assert!(app.desk.tabs.closed.is_empty());
        app.go(Screen::GamerRoom);
        assert_eq!(app.room_scroll_key(), view);
    }

    #[test]
    fn closing_a_disconnected_unit_leaves_the_primary_tab_and_other_unit_alone() {
        let mut app = workspace();
        let pid = 0xc4;
        let second = crate::catalog::units::Unit::new(pid, b"second", 2);
        app.devices.current = Some((second, 2));
        app.devices.primary = vec![pid];
        app.open_product(pid);
        let primary = Item::device(pid, false).key.unwrap();
        app.desk.tabs.close(primary.clone());
        let selected = app.window_items().into_iter().find(|i| i.selected).unwrap();
        assert_eq!(
            selected.destination,
            Open::Physical(units::Destination::Device(second, pid))
        );
        assert!(selected.text.ends_with(" (2)"));
        let offline_key = selected.key.unwrap();
        assert_ne!(offline_key, primary);
        assert!(app.desk.tabs.closed.contains(&primary));
        let returned = crate::catalog::units::Unit::new(pid, b"second", 3);
        assert_eq!(
            Item::physical(returned, pid, String::new(), false)
                .key
                .as_ref(),
            Some(&offline_key)
        );
        app.devices.cards.push(units::Card {
            unit: returned,
            pid,
            number: 2,
            status: String::new(),
            connection: String::new(),
            charge: None,
        });
        let tabs = app.window_items();
        let mut same_unit = tabs.iter().filter(|i| i.key.as_ref() == Some(&offline_key));
        assert_eq!(same_unit.next().unwrap().destination, selected.destination);
        assert!(same_unit.next().is_none());
        app.close_active_tab(offline_key.clone());
        assert_eq!(app.desk.tabs.closed, BTreeSet::from([offline_key, primary]));
        assert!(app.devices.returning_home());
    }

    #[test]
    fn closing_a_tab_respects_the_unsaved_assignment_prompt() {
        let mut app = workspace();
        app.page = Screen::Customize;
        app.desk.assignment = true;
        app.desk.changes.note(&app.action, None, true, true);
        app.jump(false);
        assert!(!app.desk.changes.asking());
        let active = app.window_items().into_iter().find(|i| i.selected).unwrap();
        app.close_active_tab(active.key.unwrap());
        assert_eq!(app.page, Screen::Customize);
        assert!(app.desk.changes.asking());
        assert!(app.desk.tabs.take_changes().is_none());
    }

    #[test]
    fn long_titles_use_spare_room_without_hiding_another_tab() {
        for (available, width, more) in [(546., 290., 0), (506., 250., 0), (505., 290., 1)] {
            let mut a = Item::device(0x271, true);
            let mut b = Item::device(0x57d, false);
            a.width = 290.;
            b.width = 250.;
            let (visible, hidden) = split(vec![a, b], available);
            assert_eq!(visible[0].width, width);
            assert_eq!(hidden.len(), more);
            assert!(
                visible.iter().map(|i| i.width + 3.).sum::<f32>() + if more > 0 { 42. } else { 0. }
                    <= available
            );
        }
    }

    #[test]
    fn header_reaches_each_connected_model_without_duplicate_transports() {
        let mut app = workspace();
        app.hardware
            .discovered(Ok(vec![0x46, 0xc0, 0xc1, 0xbe, 0xbf, 0xc4, 0xa8, 0xa7]));
        let mut items = app.window_items();
        assert_eq!(items.len(), 10);
        for item in &mut items {
            item.width = 140.;
            item.selected = item.destination == Open::Device(0xc4);
        }
        let (shown, hidden) = split(items, 770.);
        assert!(shown.iter().any(|i| i.selected));
        assert_eq!(shown.len() + hidden.len(), 10);
        assert!(shown.iter().map(|v| v.width + 3.).sum::<f32>() + 42. <= 770.);
    }
    #[test]
    fn history_skips_a_previous_usb_arrival_of_the_same_product() {
        let mut app = workspace();
        let pid = 0x00c4;
        app.hardware.discovered(Ok(vec![pid]));
        let unit = |n| crate::catalog::units::Unit::new(pid, b"same", n);
        app.hardware.arrivals.insert(pid, unit(1));
        app.go(Screen::Settings);
        app.open_product(pid);
        app.go(Screen::Macro);
        app.hardware.arrivals.insert(pid, unit(2));
        app.jump(false);
        assert_eq!(app.page, Screen::Settings);
        app.jump(true);
        assert_eq!(app.page, Screen::Macro);
    }

    #[test]
    fn back_and_forward_restore_a_device_subpage_and_macro_tab() {
        let mut app = workspace();
        app.open_performance(&PRODUCTS[&0xc4]);
        let start = app.product.position();
        app.open_product(0xa7);
        let other = app.product.position();
        app.go(Screen::Macro);
        app.remember_location();
        app.editor.view = 1;
        app.jump(false);
        assert_eq!(app.editor.view, 0);
        app.jump(false);
        assert_eq!(app.product.position(), other);
        app.jump(false);
        assert_eq!(app.hardware.selected, Some(0xc4));
        assert_eq!(app.product.position(), start);
        app.jump(true);
        assert_eq!(app.product.position(), other);
        app.open_product(0xc4);
        assert_eq!(app.product.position(), start);
        assert!(app.desk.forward.is_empty());
        assert!(app.pending.is_none());
        assert!(app.confirmation.is_none());
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn separate_raptor_cards_and_tabs_follow_the_physical_stand() {
    let mut app = App::workspace(&Context::default());
    let pid = crate::catalog::display::FAST;
    app.hardware.discovered(Ok(vec![pid]));
    app.hardware.raptors.usb = vec!["1-1".into(), "1-2".into()];
    assert_eq!(device_tiles(&app.hardware).len(), 2);
    let list = app.window_items();
    assert_eq!(list.len(), 7);
    assert_ne!(list[5].destination, list[6].destination);
    assert_eq!(list[5].text, "RAPTOR 27 (165HZ) (1)");
    assert_eq!(list[6].text, "RAPTOR 27 (165HZ) (2)");
    app.hardware.raptors.usb.remove(0);
    assert_eq!(device_tiles(&app.hardware).len(), 1);
    assert_eq!(app.window_items()[5].key, list[6].key);
    app.desk.tabs.close(list[6].key.clone().unwrap());
    assert_eq!(app.window_items().len(), 5);
    app.hardware.raptors.usb.push("1-3".into());
    let tabs = app.window_items();
    assert_eq!(tabs.len(), 6);
    assert_eq!(tabs[5].key.as_deref(), Some("stand-1-3"));
}

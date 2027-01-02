//! Local dashboard layout. Card keys only control presentation. Opening a
//! device still needs the current inventory's actual tile and connection.
use super::*;
use crate::catalog::units::Unit;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;

const LIMIT: usize = 2048;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Layout {
    pub(super) collapsed: [bool; 2],
    order: [Vec<String>; 2],
}

impl Layout {
    pub(super) fn is_empty(&self) -> bool {
        self.collapsed == [false; 2] && self.order.iter().all(Vec::is_empty)
    }

    pub(super) fn sanitize(&mut self) {
        for order in &mut self.order {
            order.truncate(LIMIT);
            let mut seen = BTreeSet::new();
            order.retain(|key| {
                (1..=96).contains(&key.len())
                    && key
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    && seen.insert(key.clone())
            });
        }
    }

    fn sort(&self, section: usize, cards: &mut [Card]) {
        let order = &self.order[section];
        if !order.is_empty() {
            let rank: BTreeMap<_, _> = order.iter().enumerate().map(|(i, k)| (k, i)).collect();
            cards.sort_by_key(|c| rank.get(&c.key).copied().unwrap_or(usize::MAX));
        }
    }

    // A disconnected card keeps its slot even if the visible cards move
    // across it. New cards start at the end in inventory order.
    fn moved(&self, cards: &[Card], change: Move) -> Option<Self> {
        let Move { section, from, to } = change;
        if from == to || from >= cards.len() || to >= cards.len() || cards.len() > LIMIT {
            return None;
        }
        let unique: BTreeSet<_> = cards.iter().map(|c| &c.key).collect();
        if unique.len() != cards.len() {
            return None;
        }
        let mut next = self.clone();
        let order = &mut next.order[section];
        let mut room = LIMIT - cards.len();
        order.retain(|k| {
            if unique.contains(k) {
                true
            } else if room > 0 {
                room -= 1;
                true
            } else {
                false
            }
        });
        let mut keys: Vec<_> = cards.iter().map(|c| c.key.clone()).collect();
        let key = keys.remove(from);
        keys.insert(to, key);
        let mut keys = keys.into_iter();
        for (slot, key) in order
            .iter_mut()
            .filter(|k| unique.contains(&**k))
            .zip(&mut keys)
        {
            *slot = key;
        }
        order.extend(keys);
        Some(next)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Card {
    pub(super) tile: Tile,
    key: String,
    // The connection can change without changing the displayed model.
    // Cancel an in-progress drag or pairing menu in that case.
    connection: Option<Unit>,
    receiver: Option<Unit>,
}

fn light_key(light: crate::wifi::Light) -> String {
    let unit = Unit::new(light.pid, light.key().as_bytes(), 0);
    format!("light-{}", unit.folder())
}

impl Card {
    fn new(app: &App, tile: Tile) -> Self {
        let mut receiver = None;
        let mut connection = None;
        let key = match tile {
            Tile::Product(pid, None) => {
                receiver = app.card_receiver(pid);
                connection = app.hardware.arrival(pid);
                match PRODUCTS.get(&pid).filter(|p| p.variant != "Shared") {
                    Some(p) => format!("model-{:04x}-{}", p.model, u8::from(p.dedicated())),
                    None => format!("connection-{pid:04x}"),
                }
            }
            Tile::Unit(unit, pid) => format!("unit-{}-{pid:04x}", unit.folder()),
            Tile::Product(_, Some(index)) => light_key(app.wifi.lights[index]),
            #[cfg(target_os = "linux")]
            Tile::Raptor(index) => {
                let id = &app.hardware.raptors.usb[index].usb;
                let unit = Unit::new(crate::catalog::display::FAST, id.as_bytes(), 0);
                format!("display-{}", unit.folder())
            }
            Tile::Module(i) => ["wifi", "profiles", "games", "macro", "studio"][i].to_owned(),
        };
        Self {
            tile,
            key,
            connection,
            receiver,
        }
    }

    pub(super) fn pairing_menu(&self, app: &mut App, response: &Response) {
        let Some(receiver) = self.receiver else {
            return;
        };
        if app.pair.busy() {
            return;
        }
        response.context_menu(|ui| {
            ui.set_width(320.);
            app.receiver_summary(ui, receiver.pid);
            if command(ui, tr("Open Pairing Utility")).clicked() {
                app.pair.receiver_for(receiver.pid);
                ui.close();
            }
        });
    }
}

pub(super) struct Board {
    pub(super) columns: usize,
    pub(super) tile: f32,
    pub(super) sections: [Vec<Card>; 2],
    generation: u64,
    pub(super) arranging: bool,
    keyboard: bool,
}

#[derive(Clone)]
struct Drag {
    generation: u64,
    section: usize,
    snapshot: Vec<Card>,
    from: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Move {
    section: usize,
    from: usize,
    to: usize,
}

impl Board {
    pub(super) fn new(app: &App, width: f32, zoom: f32) -> Self {
        let mut tiles = device_tiles(&app.hardware);
        tiles.extend(
            app.devices
                .cards
                .iter()
                .map(|card| Tile::Unit(card.unit, card.pid)),
        );
        tiles.extend(
            app.wifi
                .lights
                .iter()
                .enumerate()
                .map(|(i, l)| Tile::Product(l.pid, Some(i))),
        );
        let mut sections: [Vec<_>; 2] = [
            tiles.into_iter().map(|t| Card::new(app, t)).collect(),
            (0..MODULES.len())
                .map(|i| Card::new(app, Tile::Module(i)))
                .collect(),
        ];
        for (section, cards) in sections.iter_mut().enumerate() {
            // Exact PID duplicates without separate editor identities
            // (e.g. unknown USB functions) must still have distinct UI IDs.
            let mut counts = std::collections::HashMap::<Tile, usize>::new();
            for card in &mut *cards {
                let count = counts.entry(card.tile).or_default();
                *count += 1;
                if *count > 1 {
                    card.key.push_str(&format!("-{count}"));
                }
            }
            app.dashboard_layout().sort(section, cards);
        }
        let columns = ((width * zoom - 40.) / 280.).floor().clamp(1., 6.) as usize;
        Self {
            columns,
            tile: ((width - 40.) / columns as f32 - 20.).max(1.),
            sections,
            generation: app.hardware.tray_generation,
            arranging: app.desk.arranging,
            keyboard: app.key_navigation(),
        }
    }

    fn valid(&self, section: usize, drag: &Drag) -> bool {
        drag.section == section
            && drag.generation == self.generation
            && drag.snapshot == self.sections[section]
    }

    fn target(&self, key: Key, from: usize, len: usize) -> Option<usize> {
        let i = match key {
            Key::ArrowLeft => from.checked_sub(1)?,
            Key::ArrowRight => from + 1,
            Key::ArrowUp => from.checked_sub(self.columns)?,
            Key::ArrowDown if (from / self.columns + 1) * self.columns < len => {
                (from + self.columns).min(len - 1)
            }
            _ => return None,
        };
        (i < len).then_some(i)
    }

    pub(super) fn response(
        &self,
        ui: &mut Ui,
        r: Rect,
        section: usize,
        slot: usize,
    ) -> (Response, Option<Move>) {
        let cards = &self.sections[section];
        let id = ("dashboard", &cards[slot], self.arranging);
        if !self.arranging {
            return (hit(ui, r, id), None);
        }
        let response = ui
            .interact(r, ui.id().with(id), Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::Grab);
        if response.clicked() {
            response.request_focus();
        }
        let primary = primary_pointer(&response);
        if primary && response.drag_started() {
            response.dnd_set_drag_payload(Drag {
                generation: self.generation,
                section,
                snapshot: cards.clone(),
                from: slot,
            });
        }
        let dragging = primary && response.dragged();
        if dragging || response.has_focus() {
            border(ui, r.expand(2.), 6, SOFT);
        }
        if dragging {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            let viewport = ui.clip_rect();
            if let Some(p) = response
                .interact_pointer_pos()
                .filter(|p| viewport.contains(*p))
            {
                let dy = if p.y < viewport.top() + 24. {
                    9.
                } else if p.y > viewport.bottom() - 24. {
                    -9.
                } else {
                    0.
                };
                if dy != 0. {
                    ui.scroll_with_delta(vec2(0., dy));
                    ui.ctx().request_repaint();
                }
            }
        }
        let mut change = None;
        if let Some(drag) = response.dnd_hover_payload::<Drag>()
            && self.valid(section, &drag)
        {
            border(ui, r.expand(2.), 6, GREEN);
            if primary_drop(ui) && response.dnd_release_payload::<Drag>().is_some() {
                change = Some(Move {
                    section,
                    from: drag.from,
                    to: slot,
                });
            }
        } else if self.keyboard
            && let Some(key) = focus::arrange_key(&response)
            && let Some(to) = self.target(key, slot, cards.len())
        {
            let offset = to / self.columns;
            let dy = offset as f32 - (slot / self.columns) as f32;
            ui.scroll_to_rect(r.translate(vec2(0., dy * 240.)), None);
            change = Some(Move {
                section,
                from: slot,
                to,
            });
        }
        (response, change)
    }

    pub(super) fn save(&self, app: &mut App, change: Move) {
        if let Some(next) = app
            .dashboard_layout()
            .moved(&self.sections[change.section], change)
        {
            app.save_dashboard_layout(next);
        }
    }
}

impl App {
    fn card_receiver(&self, pid: u16) -> Option<Unit> {
        let hw = &self.hardware;
        if !hw.inventory_current {
            return None;
        }
        let receiver = hw
            .dock_route(pid)
            .map_or_else(|| hw.radios.get(&pid).copied().unwrap_or(pid), |r| r.pid);
        if !crate::pairing::RECEIVERS.iter().any(|r| r.0 == receiver)
            || hw.connected.iter().filter(|&&id| id == receiver).count() != 1
        {
            return None;
        }
        hw.arrival(receiver)
            .filter(|u| u.pid == receiver && !u.bluetooth)
    }

    pub(super) fn dashboard_toolbar(&mut self, ui: &mut Ui, o: Pos2, width: f32) -> f32 {
        if self.devices.current.is_some() || self.devices.desktop_unavailable {
            self.desk.arranging = false;
            return 14.;
        }
        let separate = width < 440.;
        let rect = rect(o, 30., 12., width - 60., 31.);
        let mut controls = child(ui, rect, "dashboard-layout");
        controls.with_layout(eframe::egui::Layout::right_to_left(Align::Center), |ui| {
            if self.desk.arranging {
                if command(ui, tr("Done")).clicked()
                    || (self.recorder.is_none()
                        && self.editor.game_take.is_none()
                        && ui.memory(|m| m.is_above_modal_layer(ui.layer_id()))
                        && !keyboard::listening(ui.ctx())
                        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)))
                {
                    self.desk.arranging = false;
                }
                if command(ui, tr("Reset")).clicked() {
                    self.save_dashboard_layout(Layout::default());
                }
            } else if command(ui, tr("Arrange")).clicked() {
                self.desk.arranging = true;
            }
        });
        let mut y = if separate { 49. } else { 14. };
        if self.desk.arranging {
            let hint = if self.key_navigation() {
                tr("Drag cards or use the arrow keys to move them.")
            } else {
                tr("Drag cards to move them.")
            };
            let help = ui.painter().layout(
                hint.to_owned(),
                FontId::proportional(13.),
                SOFT,
                width - 60.,
            );
            let h = help.size().y;
            ui.painter()
                .galley(rect.left_bottom() + vec2(0., 6.), help, SOFT);
            y = 54. + h;
        }
        y
    }
}

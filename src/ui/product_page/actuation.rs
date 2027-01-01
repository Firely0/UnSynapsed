//! Physical switch selection and actuation. Reads and previews never create a write.
use super::*;
use crate::catalog::onboard::actuation::{
    self as table, Key as Switch, Rapid, Request, Snapshot as SwitchState, Tuning,
};
use crate::catalog::units::Unit;
use crate::game_keys::response;
use std::collections::BTreeSet;
use table::priority::{GamingGate, GateRequest, GateStatus};
mod behavior;
mod gaming;
pub(in crate::ui) mod pairs;
mod presets;
mod priority;

fn live_only_hint(ui: &mut Ui) {
    caption(
        ui,
        tr("Edit this setting with slot 1 active. It is excluded from onboard profile saves."),
    );
}

#[derive(Default)]
pub(in crate::ui) struct Switches {
    live: Option<Box<SwitchState>>,
    read_generation: u64,
    waiting: Option<u16>,
    arrival: Option<Unit>,
    error: String,
    selected: BTreeSet<String>,
    separate: bool,
    drag: Option<SelectionDrag<String>>,
    depth: bool,
    priority: priority::Editor,
    behavior: behavior::Editor,
    gaming: gaming::Editor,
    preset: Option<presets::Choice>,
}
impl Switches {
    pub(super) fn gaming_map_filter(
        &self,
        pid: u16,
        slot: Option<u8>,
    ) -> Option<&table::gaming::Filter> {
        let live = self.live.as_ref()?;
        (live.pid == pid
            && slot.is_none_or(|id| id == live.slot.id)
            && self.waiting.is_none()
            && live.gaming_error.is_none())
        .then_some(&live.values.gaming)
    }
}

pub(super) struct SelectionDrag<T> {
    origin: Pos2,
    base: BTreeSet<T>,
    last_frame: u64,
}

impl boards::Board {
    pub(super) fn drag_selection<T: Clone + Ord>(
        &self,
        ui: &Ui,
        bounds: Rect,
        items: impl Iterator<Item = (usize, T)>,
        selected: &mut BTreeSet<T>,
        drag: &mut Option<SelectionDrag<T>>,
    ) -> (bool, bool) {
        let (pos, pressed, origin, add, down, cancelled) = ui.input(|i| {
            let down = i.pointer.primary_down();
            (
                if down {
                    i.pointer.interact_pos()
                } else {
                    primary_release(i)
                },
                i.pointer.primary_pressed(),
                i.pointer.press_origin(),
                i.modifiers.command || i.modifiers.ctrl,
                down,
                edit_cancelled(i),
            )
        });
        // The board can disappear for a frame when changing tabs. A release
        // after that gap must not extend the old selection.
        let frame = ui.ctx().cumulative_frame_nr();
        let Some(pt) = pos.filter(|_| ui.is_enabled() && !cancelled) else {
            *drag = None;
            return (false, add);
        };
        if pressed {
            *drag = origin
                .filter(|p| {
                    bounds.contains(*p) && ui.clip_rect().contains(*p) && ui.ui_contains_pointer()
                })
                .map(|origin| SelectionDrag {
                    origin,
                    base: if add {
                        selected.clone()
                    } else {
                        BTreeSet::new()
                    },
                    last_frame: frame,
                });
        }
        let Some(active) = drag.as_mut().filter(|d| d.last_frame + 1 >= frame) else {
            *drag = None;
            return (false, add);
        };
        active.last_frame = frame;
        let dragging = active.origin.distance(pt) > 5.;
        if dragging {
            let selection = Rect::from_two_pos(active.origin, bounds.clamp(pt));
            selected.clone_from(&active.base);
            for (idx, id) in items {
                if self.contains(idx) && selection.contains(self.bounds(idx).center()) {
                    selected.insert(id);
                }
            }
            border(ui, selection, 2, GREEN);
        }
        if !down {
            *drag = None;
        }

        (dragging, add)
    }
}

impl Switches {
    pub(super) fn invalidate(&mut self) {
        *self = Self {
            read_generation: self.read_generation,
            ..Self::default()
        };
    }
    pub(in crate::ui) fn gate_stopped(&mut self, pid: u16) {
        if self.waiting.is_none()
            && self
                .live
                .as_ref()
                .is_some_and(|s| s.pid == pid && s.snap_tap_gated)
        {
            self.invalidate();
        }
    }
    pub(in crate::ui) fn received(&mut self, pid: u16, result: Result<Box<SwitchState>, String>) {
        if self.waiting != Some(pid) {
            return;
        }
        self.waiting = None;
        self.read_generation = self.read_generation.wrapping_add(1);
        match result {
            Ok(s) => {
                self.live = Some(s);
                self.error.clear();
            }
            Err(e) => {
                self.live = None;
                self.error = e;
            }
        }
    }
}

// Edit only the chosen property, retaining each other key's independent
// response and direction settings when a selection contains mixed values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edit {
    Point(u8),
    Trigger(bool),
    Both(u8),
    Up(u8),
    Down(u8),
    Continuous(bool),
    Link,
    Reset,
}
fn key_at(current: &Tuning, model: u16, name: &str) -> (u8, Rapid) {
    let key = current.keys.get(name).copied().unwrap_or_default();
    (
        key.point.unwrap_or_else(|| table::standard(model)),
        key.rapid.unwrap_or_default(),
    )
}
fn change(selected: &BTreeSet<String>, model: u16, current: &Tuning, edit: Edit) -> Tuning {
    let mut result = Tuning::default();
    if let Edit::Continuous(on) = edit {
        result.continuous = Some(on);
        return result;
    }
    for name in selected {
        let (_, mut rapid) = key_at(current, model, name);
        let mut delta = Switch::default();
        match edit {
            Edit::Point(p) => delta.point = Some(p),
            Edit::Trigger(on) => rapid.enabled = on,
            Edit::Both(n) => {
                rapid.up = n;
                rapid.down = n;
            }
            Edit::Up(n) => rapid.up = n,
            Edit::Down(n) => rapid.down = n,
            Edit::Link => rapid.down = rapid.up,
            Edit::Reset => {
                delta.point = Some(table::standard(model));
                rapid = Rapid::default();
            }
            Edit::Continuous(_) => unreachable!(),
        }
        if (table::rapid(model) || response::supported(model)) && !matches!(edit, Edit::Point(_)) {
            delta.rapid = Some(rapid);
        }
        result.keys.insert(name.clone(), delta);
    }
    result
}
fn mm(n: u8) -> String {
    format!("{}.{:01} mm", n / 10, n % 10)
}
fn distance(ui: &mut Ui, label: &str, n: u8, min: u8, limit: u8, mixed: bool) -> Option<u8> {
    let id = ui.id().with(("travel", label));
    let prior = ui
        .data_mut(|d| d.remove_temp::<(u64, u8, u8)>(id))
        .filter(|&(frame, start, _)| frame + 1 >= ui.ctx().cumulative_frame_nr() && start == n);
    let mut preview = prior.map_or(n, |x| x.2);
    if min >= limit {
        return None;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        if mixed && prior.is_none() {
            caption(ui, tr("Mixed"));
        }
    });
    let enabled = ui.is_enabled();
    let held = scaled_amount(ui, label, &mut preview, min..=limit, 1, (" mm", 1), enabled);
    if enabled && (held || prior.is_some()) && !ui.input(edit_cancelled) {
        if ui.input(|i| i.pointer.primary_down()) {
            let frame = ui.ctx().cumulative_frame_nr();
            ui.data_mut(|d| d.insert_temp(id, (frame, n, preview)));
        } else if (held || ui.input(|i| i.pointer.primary_released())) && (mixed || preview != n) {
            return Some(preview);
        }
    }
    None
}

impl Switches {
    fn keyboard(&mut self, ui: &mut Ui, p: &Product, values: &Tuning, images: &mut photos::Photos) {
        let eligible = p
            .layout()
            .buttons
            .iter()
            .enumerate()
            .filter(|(_, b)| {
                table::address(p, b).is_some() || (p.pid == 0x244 && response::eligible(p, b))
            })
            .collect::<Vec<_>>();
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("Select All Keys")).clicked() {
                self.selected = eligible.iter().map(|(_, b)| b.id.clone()).collect();
            }
            if ui.button(tr("Deselect All Keys")).clicked() {
                self.selected.clear();
            }
            caption(
                ui,
                trf!("{0} of {1} selected", self.selected.len(), eligible.len()),
            );
        });
        caption(
            ui,
            tr("Drag across switches to select a group. Hold Ctrl or ⌘ to toggle individual keys."),
        );
        ui.add_space(12.);
        let width = ui.available_width();
        let height = if p.family == "Keypad" {
            320.
        } else {
            (width * 0.34).clamp(200., 340.)
        };
        let (bounds, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let mut board = boards::Board::illustrated(ui, p.model, bounds, &eligible, images);
        let (dragging, add) = board.drag_selection(
            ui,
            bounds,
            eligible.iter().map(|(i, b)| (*i, b.id.clone())),
            &mut self.selected,
            &mut self.drag,
        );
        let mut picked = None;
        let mut missing = vec![];
        for (i, b) in eligible {
            let on = self.selected.contains(&b.id);
            let (travel, rapid) = key_at(values, p.model, &b.id);
            let mut tip = format!("{} · {}", input_caption(&b.label), mm(travel));
            if rapid.enabled {
                tip.push(' ');
                tip.push_str(&trf!(
                    "· Rapid Trigger ↑ {0} ↓ {1}",
                    mm(rapid.up),
                    mm(rapid.down)
                ));
            }
            if !board.contains(i) {
                missing.push((b, tip, on));
                continue;
            }
            let shape = board.bounds(i);
            let (hot, click) = board.show(ui, i, true, on, tip);
            if click && !dragging {
                picked = Some(b);
            }
            let label = if self.depth {
                format!("{:.1}", f32::from(travel) / 10.)
            } else {
                input_caption(&b.label)
            };
            let line = keycap_line(
                ui,
                &label,
                shape.width(),
                (!self.depth).then_some(b.label.as_str()),
                if hot || on { GREEN } else { INK },
            );
            let clip = ui
                .painter()
                .with_clip_rect(ui.clip_rect().intersect(shape.shrink(1.)));
            if self.depth || board.labels() {
                if self.depth {
                    clip.rect_filled(shape.shrink(1.), 2, if on { SELECTED } else { PANEL });
                }
                clip.galley(shape.center() - line.size() * 0.5, line, INK);
            }
            if rapid.enabled
                && let Some(at) = board.marker(i)
            {
                clip.circle_filled(at, 2., GREEN);
            }
        }
        if !missing.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (key, tip, selected) in missing {
                    if ui
                        .selectable_label(selected, input_caption(&key.label))
                        .on_hover_text(tip)
                        .clicked()
                    {
                        picked = Some(key);
                    }
                }
            });
        }
        if let Some(b) = picked {
            if !add {
                self.selected.clear();
            }
            if !self.selected.insert(b.id.clone()) {
                self.selected.remove(&b.id);
            }
        }
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            check_option(ui, &mut self.depth, tr("Show actuation points"));
            if table::rapid(p.pid) || response::supported(p.pid) {
                caption(ui, tr("Green dot = Rapid Trigger"));
            }
        });
    }
}

impl Switches {
    fn controls(&mut self, ui: &mut Ui, p: &Product, values: &Tuning, ready: bool) -> Option<Edit> {
        let mut edit = None;
        let sample = self
            .selected
            .iter()
            .map(|id| key_at(values, p.model, id))
            .collect::<Vec<_>>();
        let travel = sample
            .first()
            .map(|v| v.0)
            .unwrap_or_else(|| table::standard(p.model));
        let mixed_travel = sample.iter().any(|v| v.0 != travel);
        let allowed = !sample.is_empty() && ready;
        let legacy = response::supported(p.pid);
        let switches = if legacy {
            p.layout()
                .buttons
                .iter()
                .filter(|b| self.selected.contains(&b.id) && response::eligible(p, b))
                .map(|b| key_at(values, p.model, &b.id))
                .collect::<Vec<_>>()
        } else {
            sample.clone()
        };
        let first = switches.first().map(|v| v.1).unwrap_or_default();
        let mixed = |test: fn(&(u8, Rapid)) -> u8| {
            switches
                .first()
                .is_some_and(|v| switches.iter().any(|r| test(r) != test(v)))
        };
        let mut trigger = first.enabled;
        let mixed_trigger = mixed(|v| u8::from(v.1.enabled));
        let split = switches.iter().any(|(_, r)| r.up != r.down);
        let mut separate = self.separate || split;
        ui.add_space(14.);
        ui.push_id((&self.selected, p.pid, self.live.as_ref().map(|s| s.slot.id)), |ui| {
            shared_card_columns(ui, 2, true, |ui, index| {
                if index == 0 {
                    card(ui, |ui| {
                        heading(ui, tr("Actuation"));
                        if sample.is_empty() {
                            caption(ui, tr("Select keys above to adjust the press distance."));
                        }
                        ui.add_enabled_ui(allowed, |ui| {
                            if let Some(next) = distance(ui, tr("Actuation Point"), travel, if legacy { 15 } else { 1 }, table::maximum(p.model), mixed_travel) {
                                edit = Some(Edit::Point(next));
                            }
                            ui.add_space(10.);
                            ui.menu_button(tr("Reset actuation"), |ui| {
                                ui.set_max_width(255.);
                                ui.label(trf!("Restore {0} and turn Rapid Trigger off for {1} selected keys?", mm(table::standard(p.model)), sample.len()));
                                if command(ui, tr("Reset selected keys")).clicked() {
                                    edit = Some(Edit::Reset);
                                    ui.close();
                                }
                            });
                        });
                    });
                } else {
                    card(ui, |ui| {
                        let header = CardHeaderSwitch::reserve(ui, tr("Rapid Trigger"), None);
                        if legacy {
                            caption(ui, tr("Choose Test switches below to use Rapid Trigger in a linked game."));
                            if switches.len() != sample.len() {
                                caption(
                                    ui,
                                    trf!("Applies to {0} of {1} selected keys. Modifier, lock and reserved keys keep their standard behavior.", switches.len(), sample.len()),
                                );
                            }
                        }
                        ui.add_enabled_ui(allowed && !switches.is_empty(), |ui| {
                            if header.show_mixed(ui, &mut trigger, tr("Enable Rapid Trigger"), mixed_trigger).changed() {
                                edit = Some(Edit::Trigger(trigger));
                            }
                            ui.add_enabled_ui(trigger && !mixed_trigger, |ui| {
                                if check_option(ui, &mut separate, tr("Separate up/downstroke sensitivity")).changed() {
                                    self.separate = separate;
                                    if !separate && split {
                                        edit = Some(Edit::Link);
                                    }
                                }
                                if separate {
                                    if let Some(n) = distance(ui, tr("Upstroke"), first.up, 1, 10, mixed(|v| v.1.up)) {
                                        edit = Some(Edit::Up(n));
                                    }
                                    if let Some(n) = distance(ui, tr("Downstroke"), first.down, 1, 10, mixed(|v| v.1.down)) {
                                        edit = Some(Edit::Down(n));
                                    }
                                } else if let Some(n) = distance(ui, tr("Sensitivity"), first.up, 1, 10, mixed(|v| v.1.up)) {
                                    edit = Some(Edit::Both(n));
                                }
                            });
                        });
                        if legacy {
                            return;
                        }
                        ui.separator();
                        let mut enabled = values.continuous.unwrap_or(false);
                        if ui.add_enabled_ui(ready, |ui| field_switch(ui, &mut enabled, tr("Continuous Rapid Trigger"))).inner.changed() {
                            edit = Some(Edit::Continuous(enabled));
                        }
                        caption(ui, tr("Applies across this profile for all switches with Rapid Trigger enabled."));
                    });
                }
            })
        });
        edit
    }
}
impl App {
    // Use the same verified onboard transaction as the full switch editor.
    pub(in crate::ui) fn native_gaming_shortcuts(&mut self, ui: &mut Ui, p: &Product) {
        let pid = p.pid;
        if !table::configurable(pid) {
            caption(ui, tr("Onboard combinations: Gaming Mode Shortcuts."));
            return;
        }
        let live = self.hardware.connected.contains(&pid)
            && !self.catalog_preview(pid)
            && !self.product.preview;
        let active = self.active_catalog_slot(pid);
        let free = self.pending.is_none() && !self.stopped;
        let state = &mut self.product.switches;
        if state
            .live
            .as_ref()
            .is_some_and(|s| !live || s.pid != pid || active.is_some_and(|a| a != s.slot.id))
        {
            state.invalidate();
        }
        if !live {
            return;
        }
        if free && state.waiting.is_none() && state.live.is_none() && state.error.is_empty() {
            self.switch_request(pid, None);
        }
        let state = &self.product.switches;
        let Some(before) = state.live.clone().filter(|s| s.pid == pid) else {
            if !state.error.is_empty() {
                caption(ui, notice(state.error.clone()));
                if ui
                    .add_enabled(free, Button::new(tr("Read switches")))
                    .clicked()
                {
                    self.switch_request(pid, None);
                }
            } else {
                caption(ui, tr("Checking switch settings…"));
            }
            return;
        };
        if let Some(error) = &before.gaming_error {
            caption(ui, notice(error.clone()));
            if ui
                .add_enabled(
                    free && state.waiting.is_none(),
                    Button::new(tr("Read switches")),
                )
                .clicked()
            {
                self.switch_request(pid, None);
            }
            return;
        }
        let (Some(mut tab), Some(mut f4)) = (before.values.gaming.tab, before.values.gaming.f4)
        else {
            if ui
                .add_enabled(
                    free && state.waiting.is_none(),
                    Button::new(tr("Read switches")),
                )
                .clicked()
            {
                self.switch_request(pid, None);
            }
            return;
        };
        let mut changed = false;
        ui.add_enabled_ui(free && state.waiting.is_none(), |ui| {
            changed |= check_option(ui, &mut tab, tr("Disable Alt + Tab")).changed();
            changed |= check_option(ui, &mut f4, tr("Disable Alt + F4")).changed();
        });
        if !changed {
            return;
        }
        let delta = Tuning {
            gaming: table::gaming::Filter {
                tab: Some(tab),
                f4: Some(f4),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut library = self.library.clone();
        let set = library.products.entry(p.model).or_default();
        let prefs = set.preferences.entry(set.selected.clone()).or_default();
        let mut desired = Tuning::local(p, prefs);
        desired.patch(&delta);
        if let Err(e) = desired.validate(p) {
            self.info(format!("{e:#}"));
            return;
        }
        desired.save(prefs);
        if library == self.library || self.update_library(library) {
            self.switch_request(pid, Some((before, delta)));
        }
    }
    fn switch_request(&mut self, pid: u16, edit: Option<(Box<SwitchState>, Tuning)>) {
        if edit.is_some() && self.product.switches.arrival != self.hardware.arrival(pid) {
            self.product.switches.invalidate();
            self.info("Reconnect the keyboard and read switches first.");
            return;
        }
        self.send(Job::Actuation(Request {
            pid,
            edit,
            gate: None,
        }));
        if self.pending.is_some() {
            self.product.switches.waiting = Some(pid);
            self.product.switches.arrival = self.hardware.arrival(pid);
        }
    }
    fn switch_gaming_gate(
        &mut self,
        p: &Product,
        before: Box<SwitchState>,
        restore: bool,
    ) -> anyhow::Result<()> {
        use anyhow::{Context as _, ensure};
        let pid = p.pid;
        let unit = self
            .hardware
            .arrival(pid)
            .context("Reconnect the keyboard and read switches first.")?;
        let profile = self
            .library
            .products
            .get(&p.model)
            .map_or("Default", |set| set.selected.as_str());
        ensure!(
            self.product.switches.arrival == Some(unit)
                && before.pid == pid
                && self.pending.is_none()
                && self.native_tap_current(unit, &before.slot, profile),
            "Snap Tap connection changed"
        );
        let command = if restore {
            let (approved, lease) = self
                .game_keys
                .native_tap
                .get(&pid)
                .context("Snap Tap session ended")?;
            ensure!(approved == profile, "Snap Tap profile changed");
            lease.restore(Some(unit), before)?
        } else {
            ensure!(
                !self.game_keys.native_tap.contains_key(&pid),
                "Snap Tap session already active"
            );
            let (lease, command) = GateRequest::start(unit, before)?;
            self.game_keys
                .native_tap
                .insert(pid, (profile.to_owned(), lease));
            command
        };
        self.send(Job::Actuation(Request {
            pid,
            edit: None,
            gate: Some(command),
        }));
        if self.pending.is_some() {
            self.product.switches.waiting = Some(pid);
        } else {
            self.retire_native_tap(pid);
        }
        Ok(())
    }
    pub(super) fn switch_panel(&mut self, ui: &mut Ui, p: &Product, customize: bool, inline: bool) {
        let width = ui.available_width();
        let full = if inline {
            width
        } else {
            self.settings_page_width(p, if customize { "Customize" } else { "Actuation" }, width)
        };
        let margin = ((width - full) / 2.).max(0.);
        let live = p.pid != 0x244
            && self.hardware.connected.contains(&p.pid)
            && !self.catalog_preview(p.pid)
            && !self.product.preview;
        let active = self.active_catalog_slot(p.pid);
        let arrival = self.hardware.arrival(p.pid);
        let free = self.pending.is_none() && !self.stopped;
        let state = &mut self.product.switches;
        if state.live.as_ref().is_some_and(|s| {
            !live
                || s.pid != p.pid
                || arrival != state.arrival
                || active.is_some_and(|a| a != s.slot.id)
        }) {
            state.invalidate();
        }
        if live && free && state.waiting.is_none() && state.live.is_none() && state.error.is_empty()
        {
            self.switch_request(p.pid, None);
        }
        let saved = self
            .library
            .products
            .get(&p.model)
            .and_then(|set| set.preferences.get(&set.selected))
            .map(|prefs| Tuning::local(p, prefs))
            .unwrap_or_default();
        let initial_gaming_only = self
            .product
            .switches
            .live
            .as_ref()
            .is_some_and(|s| s.snap_tap_gated);
        let lease = self.game_keys.native_tap.get(&p.pid);
        let profile = self
            .library
            .products
            .get(&p.model)
            .map_or("Default", |set| set.selected.as_str());
        // A press that straddles sleep cannot authorize a new table
        // write, even when the keyboard and bank appear unchanged.
        let power = self.input_generation();
        let mut gate = priority::GateChoice {
            scope: priority::review_scope(
                power,
                arrival,
                profile,
                self.product.switches.read_generation,
            ),
            enabled: initial_gaming_only,
            available: live
                && power.is_some()
                && !self.hardware.inventory_failed()
                && self.product.switches.live.as_deref().is_some_and(|s| {
                    GamingGate::available(arrival, s)
                        && arrival
                            .is_some_and(|unit| self.native_tap_current(unit, &s.slot, profile))
                }),
            locked: lease.is_some_and(|(_, lease)| lease.status() != GateStatus::Running),
        };
        let mut restore = false;
        let mut dismiss = false;
        let mut host = self
            .library
            .products
            .get(&p.model)
            .and_then(|set| set.preferences.get(&set.selected))
            .map(response::Settings::read)
            .unwrap_or_default();
        let local_interrupt = crate::game_keys::interrupt::supported(p.pid);
        let state = &mut self.product.switches;
        let mut data = if live {
            state.live.as_ref().map(|s| &s.values).unwrap_or(&saved)
        } else {
            &saved
        }
        .clone();
        if response::supported(p.pid) {
            host.combine(&mut data);
        }
        if local_interrupt {
            data.interruption = self
                .library
                .products
                .get(&p.model)
                .and_then(|s| s.preferences.get(&s.selected))
                .and_then(|prefs| crate::game_keys::interrupt::read(p, prefs));
        }
        let ready = free && (!live || state.live.is_some()) && state.waiting.is_none();
        let mut refresh = false;
        let mut next = None;
        if !inline {
            ui.add_space(16.);
        }
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(margin);
            ui.vertical(|ui| {
                ui.set_width(full);
                ui.spacing_mut().item_spacing.x = CARD_COLUMN_GAP;
                if let Some((approved, lease)) = lease {
                    match lease.status() {
                        GateStatus::Recovery | GateStatus::Detached => {
                            card(ui, |ui| {
                                heading(ui, tr("Check Snap Tap"));
                                caption(ui, trf!("Snap Tap may be off on onboard profile {0}. Return to the original profile and read switches again.", lease.slot().id));
                                let same_unit = arrival == Some(lease.unit()) && lease.status() == GateStatus::Recovery;
                                if !same_unit || approved != profile {
                                    caption(ui, tr("The original connection or profile is no longer selected. Check the table manually."));
                                }
                                ui.push_id(("check", gate.scope), |ui| ui.horizontal_wrapped(|ui| {
                                    if same_unit {
                                        let can_restore = ready && gate.available && approved == profile
                                            && state.live.as_deref().is_some_and(|s| lease.can_restore(arrival, s));
                                        restore = primary(ui, tr("Restore Snap Tap"), can_restore);
                                    }
                                    dismiss = ui.add_enabled(free, Button::new(tr("I’ll check manually"))).clicked();
                                }));
                            });
                            ui.add_space(8.);
                        }
                        GateStatus::Stopping | GateStatus::Restoring => caption(ui, tr("Checking switch settings…")),
                        _ => {}
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if live
                        && ui
                            .add_enabled(
                                free && state.waiting.is_none(),
                                Button::new(tr("Read switches")),
                            )
                            .clicked()
                    {
                        refresh = true;
                    }
                    if !live {
                        caption(
                            ui,
                            if p.pid==0x244 {tr("Local profile · Test switches before playing. Stop playback to restore standard keys.")} else if table::fixed(p.pid) {
                                tr("Local profile · connect the keyboard to edit its switch rules.")
                            } else {
                                tr("Local profile · review an onboard save to store these settings.")
                            },
                        );
                    } else if state.waiting.is_some() {
                        caption(ui, tr("Checking switch settings…"));
                    } else if !state.error.is_empty() {
                        caption(ui, trf!("Showing the local profile. {0}", notice(state.error.clone())));
                    } else if table::fixed(p.pid) && state.live.is_some() {
                        caption(ui, tr("Changes are verified on the keyboard."));
                    } else if let Some(s) = state.live.as_ref() {
                        caption(ui, trf!("Onboard profile {0} · Changes are verified on the device.", s.slot.id));
                    } else {
                        caption(ui, tr("Waiting for the device…"));
                    }
                });
                ui.add_space(8.);
                if customize {
                    if table::gaming::available(p.pid) || table::gaming::custom(p.pid) {
                        let gaming = state.gaming.show(ui, p, &data, state.live.as_deref(), ready);
                        if !gaming.empty() {
                            next = Some(Tuning { gaming, ..Default::default() });
                        }
                        ui.add_space(12.);
                    }
                    if table::modtap::available(p.pid) {
                        let error = state.live.as_ref().and_then(|s| s.modtap_error.as_ref());
                        let mut on = data.modtap.unwrap_or(true);
                        card(ui, |ui| {
                            heading(ui, tr("DUAL-PURPOSE MODIFIER KEYS"));
                            caption(ui, tr("Tap for the arrow key. Hold to use the key’s regular function."));
                            let down = if state.live.as_ref().is_some_and(|s| s.japanese_modtap()) { "Fn" } else { "Menu" };
                            ui.horizontal_wrapped(|ui| {
                                for (name, arrow) in [("Right Alt", "←"), (down, "↓"), ("Right Ctrl", "→"), ("Right Shift", "↑")] {
                                    ui.group(|ui| {
                                        ui.label(name);
                                        ui.colored_label(if on { GREEN } else { SOFT }, arrow);
                                    });
                                }
                            });
                            if let Some(message) = error {
                                caption(ui, message);
                            }
                            let key_held = ui.input(|i| !i.keys_down.is_empty() || i.modifiers.any());
                            if ui
                                .add_enabled_ui(ready && error.is_none() && !key_held, |ui| {
                                    field_switch(ui, &mut on, tr("Enable tap for arrows"))
                                })
                                .inner
                                .on_disabled_hover_text(tr("Release held keys and read the keyboard before changing this setting."))
                                .changed()
                            {
                                next = Some(Tuning {
                                    modtap: Some(on),
                                    ..Default::default()
                                });
                            }
                        });
                        ui.add_space(12.);
                    }
                    if table::priority_on_customize(p.pid) {
                        next = next.take().or(state.priority.show(ui, p, &data, state.live.as_deref(), ready, &mut gate));
                        ui.add_space(12.);
                    }
                    if !(table::behavior::zones(p.pid) || table::behavior::interrupts(p.pid) || local_interrupt) {
                        return;
                    }
                    next = next.take().or(state.behavior.show(ui, p, &data, state.live.as_deref(), ready, free));
                    return;
                }
                state.keyboard(ui, p, &data, &mut self.boards);
                if table::legacy(p.pid) {
                    caption(ui, tr("Actuation is stored on the keyboard. Rapid Trigger runs in UnSynapsed over USB."));
                } else if !crate::game_keys::depth::live(p) {
                    caption(ui, tr("Switch settings are stored on the keyboard. Connect by USB to test key travel."));
                }
                let switches = state.controls(ui, p, &data, ready).map(|edit| change(&state.selected, p.model, &data, edit));
                let preset = state.presets(ui, p, self.library.products.get(&p.model), ready);
                let priority = state.priority.show(ui, p, &data, state.live.as_deref(), ready, &mut gate);
                next = switches.or(preset).or(priority);
            });
        });
        if dismiss {
            self.game_keys.native_tap.remove(&p.pid);
            self.product.switches.invalidate();
            return;
        }
        if restore || gate.enabled != initial_gaming_only {
            if !restore && !gate.enabled {
                if let Some((_, lease)) = lease {
                    lease.stop();
                }
            } else if live
                && ready
                && let Some(before) = self.product.switches.live.clone()
                && let Err(e) = self.switch_gaming_gate(p, before, restore)
            {
                self.info(format!("{e:#}"));
            }
            return;
        }
        if refresh {
            self.switch_request(p.pid, None);
            return;
        }
        if local_interrupt
            && free
            && let Some(rule) = next.as_mut().and_then(|d| d.interruption.take())
        {
            let mut library = self.library.clone();
            let set = library.products.entry(p.model).or_default();
            let prefs = set.preferences.entry(set.selected.clone()).or_default();
            match crate::game_keys::interrupt::save(p, prefs, rule) {
                Ok(()) => {
                    self.update_library(library);
                }
                Err(e) => self.info(format!("{e:#}")),
            }
            return;
        }
        let Some(mut delta) = next.filter(|_| ready) else {
            return;
        };
        if delta.empty() {
            return;
        }
        host.split(p, &data, &mut delta);
        let mut library = self.library.clone();
        let set = library.products.entry(p.model).or_default();
        let prefs = set.preferences.entry(set.selected.clone()).or_default();
        if response::supported(p.pid)
            && let Err(e) = host.save(p, prefs)
        {
            self.info(format!("{e:#}"));
            return;
        }
        if !delta.empty() {
            let mut desired = saved;
            desired.patch(&delta);
            if let Err(e) = desired.validate(p) {
                self.info(format!("{e:#}"));
                return;
            }
            desired.save(prefs);
        }
        if (library == self.library || self.update_library(library))
            && !delta.empty()
            && live
            && let Some(before) = self.product.switches.live.clone()
        {
            self.switch_request(p.pid, Some((before, delta)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_ranges_end_at_release_and_respect_interrupted_drags() {
        use crate::ui::test_input;
        let p = &PRODUCTS[&719];
        let keys = ["KEY_A", "KEY_S", "KEY_D"].map(|id| {
            p.layout()
                .buttons
                .iter()
                .enumerate()
                .find(|(_, b)| b.id == id)
                .unwrap()
        });
        let ctx = Context::default();
        let mut state = Switches::default();
        let draw = |s: &mut Switches, events| {
            let mut points = [Pos2::ZERO; 3];
            let mut tap = None;
            test_input::frame(&ctx, 880., events, |ui| {
                let (bounds, _) = ui.allocate_exact_size(vec2(880., 300.), Sense::hover());
                let mut board = boards::Board::new(ui, p.model, bounds, &keys);
                points = keys.map(|(i, _)| board.bounds(i).center());
                let (dragging, add) = board.drag_selection(
                    ui,
                    bounds,
                    keys.iter().map(|(i, b)| (*i, b.id.clone())),
                    &mut s.selected,
                    &mut s.drag,
                );
                for (i, _) in keys {
                    if board.show(ui, i, true, false, String::new()).1 && !dragging {
                        tap = Some((i, add));
                    }
                }
            });
            (points, tap)
        };
        let ([a, s, d], _) = draw(&mut state, vec![]);
        let inset = vec2(8., 8.);
        let from = a - inset;
        let to = s + inset;
        let [hover, press, moved, release] = test_input::drag(from, to, PointerButton::Primary);
        draw(&mut state, vec![hover, press]);
        draw(&mut state, vec![Event::PointerMoved(a + inset)]);
        assert_eq!(state.selected, ["KEY_A".into()].into());
        draw(
            &mut state,
            vec![moved, release, Event::PointerMoved(d + inset)],
        );
        assert_eq!(state.selected, ["KEY_A".into(), "KEY_S".into()].into());
        for interrupted in test_input::interruptions(to)
            .into_iter()
            .chain([vec![test_input::touch(TouchPhase::Cancel, to)], vec![]])
        {
            let [hover, press, moved, release] = test_input::drag(from, to, PointerButton::Primary);
            draw(&mut state, vec![hover, press]);
            draw(&mut state, vec![Event::PointerMoved(a + inset)]);
            if interrupted.is_empty() {
                test_input::frame(&ctx, 880., vec![], |_| {});
            } else {
                draw(&mut state, interrupted);
            }
            draw(&mut state, vec![moved, release]);
            assert_eq!(state.selected, ["KEY_A".into()].into());
            assert!(state.drag.is_none());
        }
        for event in test_input::mixed_drag(from, to) {
            draw(&mut state, vec![event]);
        }
        assert_eq!(state.selected, ["KEY_A".into()].into());

        // Ctrl adds to the original range, even if released before the pointer.
        state.selected = ["KEY_D".into()].into();
        let [hover, press, moved, release] = test_input::drag(from, to, PointerButton::Primary);
        draw(
            &mut state,
            vec![Event::ModifiersChanged(Modifiers::CTRL), hover, press],
        );
        draw(
            &mut state,
            vec![Event::ModifiersChanged(Modifiers::NONE), moved],
        );
        draw(&mut state, vec![release, Event::PointerGone]);
        assert_eq!(
            state.selected,
            ["KEY_A".into(), "KEY_S".into(), "KEY_D".into()].into()
        );
        for button in [PointerButton::Secondary, PointerButton::Primary] {
            let [hover, press, _, release] = test_input::drag(s, s, button);
            draw(
                &mut state,
                vec![Event::ModifiersChanged(Modifiers::CTRL), hover, press],
            );
            let (_, tap) = draw(&mut state, vec![release, Event::PointerMoved(d)]);
            assert_eq!(
                tap,
                (button == PointerButton::Primary).then_some((keys[1].0, true))
            );
        }
    }

    #[test]
    fn interrupted_keys_never_apply_the_actuation_distance() {
        use crate::ui::test_input;
        let ctx = Context::default();
        let draw = |events| {
            let mut edit = None;
            let output = test_input::frame(&ctx, 430., events, |ui| {
                edit = distance(ui, "Press", 13, 1, 40, true).or(edit);
            });
            (output, edit)
        };
        let from = test_input::handle(&draw(vec![]).0, 8.);
        let to = from + vec2(90., 0.);
        for events in test_input::interruptions(to).into_iter().chain([vec![]]) {
            let [hover, press, drag, release] = test_input::drag(from, to, PointerButton::Primary);
            assert!(draw(vec![hover, press]).1.is_none());
            assert!(draw(vec![drag]).1.is_none());
            let cancelled = !events.is_empty();
            assert!(draw(events).1.is_none());
            assert_eq!(draw(vec![release]).1.is_some(), !cancelled);
            assert!(draw(vec![]).1.is_none());
        }
    }

    #[test]
    fn depth_and_direction_edits_preserve_other_mixed_values() {
        let selected = BTreeSet::from(["a".into(), "b".into()]);
        let mut state = Tuning {
            keys: [("a", 2, 8), ("b", 5, 3), ("c", 9, 4)]
                .into_iter()
                .map(|(id, up, down)| {
                    (
                        id.to_owned(),
                        Switch {
                            release: None,
                            point: Some(14),
                            rapid: Some(Rapid {
                                enabled: true,
                                up,
                                down,
                            }),
                        },
                    )
                })
                .collect(),
            continuous: None,
            ..Default::default()
        };
        state.patch(&change(&selected, 719, &state, Edit::Point(2)));
        for (k, point, up, down) in [("a", 2, 2, 8), ("b", 2, 5, 3), ("c", 14, 9, 4)] {
            assert_eq!(
                key_at(&state, 719, k),
                (
                    point,
                    Rapid {
                        enabled: true,
                        up,
                        down
                    }
                )
            );
        }
        state.patch(&change(&selected, 719, &state, Edit::Down(4)));
        assert_eq!(
            key_at(&state, 719, "a").1,
            Rapid {
                enabled: true,
                up: 2,
                down: 4
            }
        );
        assert_eq!(
            key_at(&state, 719, "b").1,
            Rapid {
                enabled: true,
                up: 5,
                down: 4
            }
        );
        assert!(change(&BTreeSet::new(), 719, &state, Edit::Reset).empty());
    }
}

//! Editing is local to the draft. The device canvas never opens a transport.
use super::*;
#[cfg(test)]
use crate::catalog::scenes::FrameIssue;
use crate::studio::layout::{self, Cell, GROUPS, Layout, Selection};
use crate::ui::studio::{StudioMap, frame_issue};
use std::collections::BTreeSet;

pub(super) type Maps = BTreeMap<Output, StudioMap>;
type Set = BTreeSet<u16>;

mod arrange;
#[cfg(test)]
mod tests;
/// Canvas shortcut rows, listed on hover over the toolbar's shortcuts icon.
const SHORTCUTS: [&str; 12] = [
    "Undo — Ctrl+Z · Redo — Ctrl+Shift+Z or Ctrl+Y",
    "Copy — Ctrl+C · Copy all layers — Ctrl+Shift+C",
    "Paste — Ctrl+V · Paste all layers — Ctrl+Shift+V",
    "Duplicate layer — Ctrl+D · Delete layer — Delete",
    "Save — Ctrl+S or Enter · Rename layer — Ctrl+E",
    "Selector S · Pen P · Paint Bucket B · Move M · Clear Selection C",
    "Exit Move — Esc · Fit all — Ctrl+Shift+F · Actual size — Ctrl+F",
    "Device names — Ctrl+L · Pan — Space + drag · Zoom — Ctrl + wheel",
    "Select lights — drag or Ctrl-click · Shift-drag adds · Alt-drag removes",
    "Turn off on the selected lights — Delete · Drop the light selection — Esc",
    "Select all or invert — All and Invert above the canvas",
    "Move device — drag the handle",
];
// These shortcuts are handled by egui's COMMAND modifier. Keep the
// physical Ctrl legends on the keyboard drawings unchanged.
fn shortcut_label(text: &str) -> String {
    if cfg!(target_os = "macos") {
        text.replace("Ctrl", "Cmd")
            .replace("Strg", "Cmd")
            .replace("Alt", "Option")
    } else {
        text.to_owned()
    }
}

fn shortcuts_panel(ui: &mut Ui) {
    ui.set_max_width(380.);
    ui.label(RichText::new(tr("Canvas shortcuts")).strong());
    ui.separator();
    for row in SHORTCUTS {
        ui.label(shortcut_label(tr(row)));
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Tool {
    #[default]
    Select,
    Pen,
    Bucket,
    Move,
    Clear,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum CanvasAction {
    Copy,
    Paste,
    Move,
    Reset,
    Clear,
    Refresh,
}
fn canvas_menu(response: &Response, can_paste: bool) -> Option<CanvasAction> {
    let mut action = None;
    response.clone().context_menu(|ui| {
        if ui.button(tr("Copy Selected Effect")).clicked() {
            action = Some(CanvasAction::Copy);
        }
        if ui
            .add_enabled(can_paste, Button::new(tr("Paste")))
            .clicked()
        {
            action = Some(CanvasAction::Paste);
        }
        if ui
            .button(tr("Move"))
            .on_hover_text(tr(
                "Make all devices repositionable. Press ESC to exit this mode.",
            ))
            .clicked()
        {
            action = Some(CanvasAction::Move);
        }
        if ui.button(tr("Reset to Default")).clicked() {
            action = Some(CanvasAction::Reset);
        }
        if ui.button(tr("Clear Selection")).clicked() {
            action = Some(CanvasAction::Clear);
        }
        if ui.button(tr("Refresh")).clicked() {
            action = Some(CanvasAction::Refresh);
        }
        if action.is_some() {
            ui.close();
        }
    });
    action
}
#[derive(Clone, Copy, PartialEq)]
enum Op {
    Set,
    Add,
    Remove,
    Toggle,
}
impl Op {
    fn from(m: Modifiers, pen: bool) -> Self {
        if m.alt {
            Self::Remove
        } else if m.command {
            Self::Toggle
        } else if m.shift || pen {
            Self::Add
        } else {
            Self::Set
        }
    }
    fn apply(self, prior: &Set, hits: &Set) -> Set {
        match self {
            Self::Set => hits.clone(),
            Self::Add => prior.union(hits).copied().collect(),
            Self::Remove => prior.difference(hits).copied().collect(),
            Self::Toggle => prior.symmetric_difference(hits).copied().collect(),
        }
    }
}

struct StrokeState {
    origin: Pos2,
    last: Pos2,
    hits: Set,
    initial: Set,
    op: Op,
}
/// The selected lights. Selecting never changes an effect.
#[derive(Clone)]
pub(super) struct Picks {
    target: Output,
    layout: u8,
    cells: Set,
    /// Every light of a device that can play this.
    whole: bool,
    /// A layer that covers exactly these lights.
    cover: Layer,
}
impl Picks {
    pub(super) fn apply(&self, l: &mut Layer) {
        l.copy_selection(&self.cover);
        if self.whole && l.kind == Kind::Reactive {
            // Without single lights it uses the native reactive preset.
            l.select_all();
        }
    }
    /// Exactly these lights, for an effect of this kind.
    pub(super) fn cover(&self, kind: Kind) -> Layer {
        let mut l = Layer::new(kind, 1);
        self.apply(&mut l);
        l
    }
}
#[derive(Default)]
pub(super) struct Canvas {
    pub(super) picks: Option<Picks>,
    /// The canvas shows the selected lights, so Delete and Esc mean them.
    picks_shown: bool,
    /// Delete or Backspace was pressed for the selection.
    clear: bool,
    /// An effect was dropped here, for the lights of this layer.
    dropped: Option<(Kind, Layer)>,
    // Preview only the canvas pointer. No keyboard input in the editor.
    pulse: Option<(Output, u16, Instant, Rgb)>,
    pub(super) simulated_buttons: Option<crate::studio::trigger::Button>,
    // One playback seed across outputs, pauses and scrubbing. Rewind or
    // loading another scene clears it without editing the saved layers.
    pub(super) preview_phases: Option<std::hash::RandomState>,
    hover_key: Option<(Output, u16)>,
    tool: Tool,
    pub(super) current: Option<Output>,
    search: String,
    variants: BTreeMap<Output, u8>,
    zoom: f32,
    pan: Vec2,
    fit: f32,
    hand: bool,
    pub(super) center: bool,
    drawing: Option<StrokeState>,
    no_names: bool,
    single_preview: bool,
    placement: Option<arrange::Drawing>,
    active_drawing: Option<arrange::Drawing>,
    pub(super) rename: bool,
    clipboard: Vec<Layer>,
    pub(super) save: bool,
    pub(super) retry_lighting: Option<u16>,
    pub(super) preview_height: Option<f32>,
    pub(super) drawn_preview_height: Option<f32>,
    offline_keys: Option<Output>,
    notice: String,
}

fn model(t: Output) -> u16 {
    match t {
        Output::Product(id) => id,
        Output::Mouse => crate::model::WIRED,
        Output::Dock => crate::model::DOCK,
    }
}
fn saved_layout(t: &Timeline, target: Output) -> Option<u8> {
    t.layers
        .iter()
        .filter(|l| l.target == Some(target))
        .find_map(|l| l.pixels.as_ref().map(|p| p.layout))
}

// A keyboard can have a complete LED table without a corresponding
// physical drawing. Uniform square cells on an empty background convey
// logical order. This distinction does not alter the live frame check.
fn generic_keyboard_grid(pid: u16, map: &Layout) -> bool {
    crate::catalog::PRODUCTS
        .get(&pid)
        .is_some_and(|p| matches!(p.family, "Keyboard" | "Laptop"))
        && map.cells.len() > 1
        && map.cells.iter().all(|cell| {
            let [_, _, w, h] = cell.bounds;
            w != 0 && w == h && w == map.cells[0].bounds[2]
        })
        && art::for_layout(map).bounds().is_none()
}

// A zone-only timeline has no saved regional layout ID. Offer a drawing
// only when every variant shares the same geometry. The separate swatches
// below need only the same zone IDs, even if the key shapes differ.
fn offline_zone_layout(pid: u16) -> Option<u8> {
    let mut variants = layout::design::variants(pid);
    let (id, first) = variants.next()?;
    (!first.individual_lights() && variants.all(|(_, m)| std::ptr::eq(first, m))).then_some(id)
}
pub(super) fn offline_zones(target: Output) -> Option<Vec<(u8, &'static str)>> {
    let pid = match target {
        Output::Mouse => {
            return Some(
                crate::model::route(crate::model::WIRED)
                    .model
                    .zones
                    .to_vec(),
            );
        }
        Output::Dock => return Some(vec![(crate::model::DOCK_ZONE, "Dock")]),
        Output::Product(id) => id,
    };
    let mut variants = layout::design::variants(pid);
    let (_, first) = variants.next()?;
    if first.individual_lights() {
        return None;
    }
    let regions = |layout: &Layout| layout.visible().map(|c| c.region).collect::<BTreeSet<_>>();
    let ids = regions(first);
    if variants
        .any(|(_, m)| m.individual_lights() || (!std::ptr::eq(m, first) && regions(m) != ids))
    {
        return None;
    }
    Some(
        ids.into_iter()
            .map(|id| {
                let name = match id {
                    0 => "All zones",
                    1 => "Wheel",
                    4 => "Logo",
                    5 => "Backlight",
                    10 => "Underglow",
                    16 => "Right",
                    17 => "Left",
                    _ => "Zone",
                };
                (id, name)
            })
            .collect(),
    )
}
fn locale(id: u8) -> &'static str {
    match id {
        1 => "US",
        2 => "Greek",
        3 => "German",
        4 => "French",
        5 => "Russian",
        6 => "UK",
        7 => "Nordic",
        8 => "Traditional Chinese",
        9 => "Korean",
        10 => "Turkish",
        11 => "Thai",
        12 => "Japanese",
        13 => "Brazilian",
        14 => "Latin American",
        15 => "Swiss",
        16 => "Spanish",
        17 => "Italian",
        18 => "Portuguese",
        _ => "Layout",
    }
}
pub(super) fn layout_name(id: u8) -> String {
    format!("{} ({id})", tr(locale(id)))
}
fn zone(c: &Cell, z: &[(u8, &str)]) -> u8 {
    if z.iter().any(|p| p.0 == c.region) {
        c.region
    } else if z.iter().any(|p| p.0 == 5) {
        5
    } else {
        z.first().map_or(0, |p| p.0)
    }
}
fn bucket(c: &Cell, map: &Layout) -> Set {
    let first = c.groups.trailing_zeros();
    map.visible()
        .filter(|p| {
            if first < 32 {
                p.groups & (1 << first) != 0
            } else {
                p.region == c.region
            }
        })
        .map(|p| p.id)
        .collect()
}

impl Canvas {
    fn input(&mut self, ui: &mut Ui, t: &mut Timeline, active: &mut usize) {
        self.save = false;
        self.clear = false;
        if !ui.is_enabled()
            || ui.ctx().memory(|m| m.focused().is_some())
            || ui.input(|i| i.pointer.any_down())
        {
            return;
        }
        let ctrl = Modifiers::COMMAND;
        let both = ctrl | Modifiers::SHIFT;
        let key = |m, k| ui.input_mut(|i| i.consume_key(m, k));
        if self.tool == Tool::Move && key(Modifiers::NONE, Key::Escape) {
            self.tool = Tool::Select;
        }
        if key(both, Key::F) {
            self.reset_view();
        } else if key(ctrl, Key::F) {
            self.reset_view();
            self.zoom = 1.;
        }
        if key(ctrl, Key::L) {
            self.no_names = !self.no_names
        }
        if key(ctrl, Key::E) {
            self.rename = true;
        }
        if key(ctrl, Key::S) || key(Modifiers::NONE, Key::Enter) {
            self.save = true;
        }
        if key(ctrl, Key::D) && t.layers.len() < 32 {
            t.layers.insert(*active, t.layers[*active].clone());
        }
        if self.picks_shown && self.picks.is_some() && self.tool == Tool::Select {
            self.clear = key(Modifiers::NONE, Key::Delete) || key(Modifiers::NONE, Key::Backspace);
            if !self.center && key(Modifiers::NONE, Key::Escape) {
                self.picks = None;
            }
        } else if (key(Modifiers::NONE, Key::Delete) || key(Modifiers::NONE, Key::Backspace))
            && t.layers.len() > 1
        {
            t.layers.remove(*active);
            *active = (*active).min(t.layers.len() - 1);
        }
        for (k, tool) in [
            (Key::S, Tool::Select),
            (Key::P, Tool::Pen),
            (Key::B, Tool::Bucket),
            (Key::M, Tool::Move),
            (Key::C, Tool::Clear),
        ] {
            if key(Modifiers::NONE, k) {
                self.tool = tool;
                self.hand = false;
            }
        }
        if key(both, Key::C) {
            self.clipboard = t.layers.clone();
            self.notice = format!("Copied {} layers", t.layers.len());
        } else if key(ctrl, Key::C) || ui.input(|i| i.events.contains(&Event::Copy)) {
            self.clipboard = vec![t.layers[*active].clone()];
            self.notice = "Copied effect".into();
        }
        let all = key(both, Key::V);
        if all
            || key(ctrl, Key::V)
            || ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Paste(_))))
        {
            self.paste(t, *active, None, all);
        }
    }

    fn paste(&mut self, t: &mut Timeline, active: usize, target: Option<Output>, all: bool) {
        if self.clipboard.is_empty() {
            return;
        }
        let count = if all { self.clipboard.len() } else { 1 };
        if t.layers.len() - 1 + count > 32 {
            self.notice = "A timeline can contain up to 32 layers.".into();
            return;
        }
        let dst_folder = t.layers[active].folder.clone();
        let destination = &t.layers[active];
        let length = t.length;
        let layers = self
            .clipboard
            .iter()
            .take(count)
            .cloned()
            .map(|mut l| {
                l.folder.clone_from(&dst_folder);
                if let Some(picks) = &self.picks {
                    picks.apply(&mut l);
                } else if let Some(id) = target
                    && destination.target != Some(id)
                {
                    l.target = Some(id);
                    l.instance = None;
                    l.select_all();
                } else {
                    l.copy_selection(destination);
                }
                l.end = l.end.min(length);
                l.start = l.start.min(l.end - 1);
                l
            })
            .collect::<Vec<_>>();
        t.layers.splice(active..=active, layers);
        self.notice = "Pasted onto selection".into();
    }

    fn apply_action(
        &mut self,
        action: CanvasAction,
        t: &mut Timeline,
        active: usize,
        target: Output,
    ) {
        match action {
            CanvasAction::Copy => {
                self.clipboard = vec![t.layers[active].clone()];
                self.notice = "Copied effect".into();
            }
            CanvasAction::Paste => self.paste(t, active, Some(target), false),
            CanvasAction::Move => {
                self.tool = Tool::Move;
                self.hand = false;
            }
            CanvasAction::Reset => {
                t.layers[active].reset();
                self.notice = "Reset effect".into();
            }
            CanvasAction::Clear => {
                let layer = &mut t.layers[active];
                if layer.target.is_none_or(|t| t == target) {
                    layer.target = Some(target);
                    layer.clear_selection();
                }
            }
            CanvasAction::Refresh => self.retry_lighting = Some(model(target)),
        }
    }

    pub(super) fn reset_view(&mut self) {
        self.zoom = 0.;
        self.fit = 0.;
        self.pan = Vec2::ZERO;
        self.drawing = None;
    }

    pub(super) fn focus_target(&mut self, target: Output) {
        self.current = Some(target);
        self.single_preview = true;
        self.picks = None;
        self.reset_view();
    }
    /// Show every device again.
    fn show_all(&mut self) {
        self.single_preview = false;
        self.picks = None;
    }

    pub(super) fn choose(&mut self, ui: &mut Ui, l: &mut Layer, zones: &Zones) -> Option<Output> {
        let old = l.target;
        {
            // A combo can expand after egui wraps only its label. Reserve
            // the whole selector so it cannot widen the workspace.
            let width = 230.;
            let row = text_width(ui, tr("Device"), 14.) + width + ui.spacing().item_spacing.x + 6.;
            ui.allocate_ui_with_layout(
                vec2(row, ui.spacing().interact_size.y),
                eframe::egui::Layout::left_to_right(Align::Center),
                |ui| {
                    ui.label(tr("Device"));
                    ComboBox::from_id_salt("layer-output")
                        .width(width)
                        .truncate()
                        .selected_text(
                            arrange::Drawing::of(l).map_or_else(
                                || tr("All devices").to_owned(),
                                arrange::Drawing::name,
                            ),
                        )
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_value(&mut l.target, None, tr("All devices"))
                                .clicked()
                            {
                                self.show_all();
                            }
                            if l.target.is_none() && zones.len() > 1 {
                                ui.menu_button(tr("Show on canvas"), |ui| {
                                    for &t in zones.keys() {
                                        let on = self.current == Some(t);
                                        if layout::variants(model(t)).next().is_some()
                                            && ui.selectable_label(on, output_name(t)).clicked()
                                        {
                                            self.focus_target(t);
                                            ui.close();
                                        }
                                    }
                                });
                            }
                            for &t in zones.keys() {
                                ui.selectable_value(&mut l.target, Some(t), output_name(t));
                            }
                        });
                },
            );
            crate::ui::style::editable_menu(ui, tr("Design offline"), |ui| {
                ui.add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text(tr("Find a lighting layout"))
                        .desired_width(250.),
                );
                let filter = self.search.trim().to_lowercase();
                let mut models = layout::design::models()
                    .map(Output::model)
                    .filter(|t| {
                        !zones.contains_key(t)
                            && (output_name(*t).to_lowercase().contains(&filter)
                                || t.name().to_lowercase().contains(&filter))
                            && (matches!(t, Output::Mouse | Output::Dock)
                                || layout::design::variants(model(*t))
                                    .any(|(_, m)| m.individual_lights()))
                    })
                    .collect::<Vec<_>>();
                models.sort_by_key(|t| output_name(*t));
                ScrollArea::vertical().max_height(300.).show(ui, |ui| {
                    if models.is_empty() {
                        ui.weak(tr("No matching layouts"));
                    }
                    for t in models {
                        if ui
                            .selectable_value(&mut l.target, Some(t), output_name(t))
                            .clicked()
                        {
                            self.search.clear();
                            ui.close();
                        }
                    }
                });
            });
            if old != l.target {
                self.show_all();
                l.mask.clear();
                l.pixels = None;
                l.instance = None;
            }
        }
        if l.target.is_none() && self.current.is_some_and(|t| !zones.contains_key(&t)) {
            self.show_all();
        }
        self.locate(l, zones)
    }

    /// Resolve which device the canvas shows without drawing anything, so the
    /// page shell can offer the same quick selections above the columns.
    fn locate(&mut self, l: &Layer, zones: &Zones) -> Option<Output> {
        let target = l
            .target
            .or_else(|| self.current.filter(|v| zones.contains_key(v)))
            .or_else(|| {
                zones
                    .keys()
                    .find(|t| layout::variants(model(**t)).next().is_some())
                    .copied()
            });
        let drawing = arrange::Drawing::of(l);
        if self.active_drawing != drawing {
            self.active_drawing = drawing;
            self.placement = drawing;
            // Another layer on the same drawing can use the same selection.
            self.picks
                .take_if(|p| drawing.is_some_and(|d| arrange::Drawing::of(&p.cover) != Some(d)));
            self.reset_view();
        }
        if self.current != target {
            self.current = target;
            self.picks = None;
            self.reset_view();
        }
        target
    }

    fn overview_visible(&self, all_devices: bool) -> bool {
        all_devices && self.tool == Tool::Select && !self.single_preview
    }

    pub(super) fn tools(&mut self, ui: &mut Ui, all_devices: bool) {
        for (tool, name, tip) in [
            (
                Tool::Select,
                tr("Selector"),
                tr("S · Drag a box or Ctrl-click individual lights"),
            ),
            (
                Tool::Pen,
                tr("Pen"),
                tr("P · Draw onto lights. Alt-drag to erase"),
            ),
            (
                Tool::Bucket,
                tr("Paint Bucket"),
                tr("B · Fill the highlighted group"),
            ),
            (
                Tool::Move,
                tr("Move"),
                tr("M · Arrange devices to direct traveling effects"),
            ),
            (
                Tool::Clear,
                tr("Clear Selection"),
                tr("C · Remove the applied effect from selected lights"),
            ),
        ] {
            if ui
                .selectable_label(!self.hand && self.tool == tool, name)
                .on_hover_text(shortcut_label(tip))
                .clicked()
            {
                self.tool = tool;
                self.hand = false;
            }
        }
        ui.separator();
        if all_devices
            && self.single_preview
            && self.tool == Tool::Select
            && small(ui, tr("All devices")).clicked()
        {
            self.show_all();
        }
        if self.tool != Tool::Move && !self.overview_visible(all_devices) {
            let zoom = if self.zoom > 0. {
                self.zoom
            } else {
                self.fit.max(0.1)
            };
            let steps = [0.1, 0.25, 0.5, 1., 2., 3., 4.];
            if small(ui, "−").clicked() {
                self.zoom = steps
                    .into_iter()
                    .rev()
                    .find(|&s| s < zoom - 0.001)
                    .unwrap_or(0.1);
            }
            if ui
                .small_button(format!("{:.0}%", zoom * 100.))
                .on_hover_text(shortcut_label(tr("Actual size · Ctrl + F")))
                .clicked()
            {
                self.reset_view();
                self.zoom = 1.;
            }
            if small(ui, "+").clicked() {
                self.zoom = steps.into_iter().find(|&s| s > zoom + 0.001).unwrap_or(4.);
            }
            if small(ui, tr("Fit all"))
                .on_hover_text(shortcut_label(tr("Fit to canvas · Ctrl + Shift + F")))
                .clicked()
            {
                self.reset_view();
            }
            ui.toggle_value(&mut self.hand, tr("Pan"))
                .on_hover_text(shortcut_label(tr(
                    "Space + drag to pan · Ctrl + wheel to zoom",
                )));
        }
        ui.separator();
        small(ui, "?").on_hover_ui(shortcuts_panel);
        if !self.notice.is_empty() && ui.small_button(notice(&self.notice)).clicked() {
            self.notice.clear();
        }
    }
}
pub(super) struct Board<'a> {
    pub(super) target: Output,
    pub(super) id: u8,
    pub(super) layout: &'a Layout,
    pub(super) pixels: bool,
    /// Connected, but its layout isn't confirmed. Lights named on a guessed
    /// layout would keep the whole lighting from playing there.
    guessed: bool,
    pub(super) zones: Vec<(u8, &'static str)>,
}
impl Board<'_> {
    fn initial(&self, l: &Layer) -> Set {
        if self.pixels {
            l.pixels.as_ref().map_or_else(Set::new, |p| p.cells.clone())
        } else {
            self.layout
                .visible()
                .filter(|c| l.mask.contains(&zone(c, &self.zones)))
                .map(|c| c.id)
                .collect()
        }
    }
    fn selection(&self, l: &Layer) -> Set {
        if l.selection_cleared() {
            Set::new()
        } else if l.mask.is_empty() && l.pixels.is_none() {
            self.layout.all()
        } else if !l.mask.is_empty() {
            self.layout
                .visible()
                .filter(|c| l.mask.contains(&zone(c, &self.zones)))
                .map(|c| c.id)
                .collect()
        } else {
            self.initial(l)
        }
    }
    fn set(&self, l: &mut Layer, cells: Set) {
        if l.target != Some(self.target) {
            l.instance = None;
        }
        l.target = Some(self.target);
        if cells.is_empty() || (!self.pixels && self.zones.is_empty()) {
            l.clear_selection();
            return;
        }
        l.select_all();
        if self.pixels && self.guessed && !self.layout.preview_only() && cells == self.layout.all()
        {
            return;
        }
        if self.pixels {
            // Selecting All should restore the native reactive preset path.
            if self.layout.preview_only() || l.kind != Kind::Reactive || cells != self.layout.all()
            {
                l.pixels = Some(Selection {
                    layout: self.id,
                    cells,
                });
            }
        } else {
            l.mask = self
                .layout
                .visible()
                .filter(|c| cells.contains(&c.id))
                .map(|c| zone(c, &self.zones))
                .collect();
            if l.mask.is_empty() {
                l.clear_selection();
            }
        }
    }
    /// The selected lights on this device.
    fn picked(&self, picks: &Option<Picks>) -> Set {
        picks
            .as_ref()
            .filter(|p| p.target == self.target && p.layout == self.id)
            .map_or_else(Set::new, |p| p.cells.clone())
    }
    /// Select these lights. A device without single lights selects whole zones.
    /// Keep the drawing of the layer in view, one model can have several.
    fn pick(&self, l: &Layer, mut cells: Set) -> Option<Picks> {
        let all = self.layout.all();
        if !self.pixels {
            let zones = self
                .layout
                .visible()
                .filter(|c| cells.contains(&c.id))
                .map(|c| zone(c, &self.zones))
                .collect::<BTreeSet<_>>();
            cells = self
                .layout
                .visible()
                .filter(|c| zones.contains(&zone(c, &self.zones)))
                .map(|c| c.id)
                .collect();
        }
        if cells.is_empty() {
            return None;
        }
        let whole = cells == all && !self.layout.preview_only();
        let mut cover = Layer::new(Kind::Static, 1);
        if whole && !self.pixels {
            cover = whole_device(Some(self.target));
        } else {
            // Name every light, even all of them. Moving colors and the
            // center of an effect need single lights.
            self.set(&mut cover, cells.clone());
        }
        if l.target == Some(self.target) {
            cover.instance = l.instance;
        }
        Some(Picks {
            target: self.target,
            layout: self.id,
            cells,
            whole,
            cover,
        })
    }
    /// Turn the effect off on the selected lights.
    fn remove(&self, l: &mut Layer, hits: &Set) {
        let covered = self.selection(l);
        if !covered.is_disjoint(hits) {
            self.set(l, covered.difference(hits).copied().collect());
        }
    }
    pub(super) fn quick(&self, ui: &mut Ui, l: &mut Layer, picks: &mut Option<Picks>) {
        let bits = self.layout.visible().fold(0, |bits, c| bits | c.groups);
        let hits = self.picked(picks);
        if self.pixels {
            let all = self.layout.all();
            ui.label(trf!("{0} / {1} lights", hits.len(), all.len()));
            if small(ui, tr("All")).clicked() {
                *picks = self.pick(l, all.clone());
            }
            if small(ui, tr("Invert")).clicked() {
                *picks = self.pick(l, all.difference(&hits).copied().collect());
            }
            if bits != 0 {
                ui.menu_button(tr("Quick selections"), |ui| {
                    for (i, &label) in GROUPS.iter().enumerate() {
                        if bits & (1 << i) != 0 && ui.button(tr(label)).clicked() {
                            let group = self
                                .layout
                                .visible()
                                .filter(|c| c.groups & (1 << i) != 0)
                                .map(|c| c.id)
                                .collect();
                            let op = Op::from(ui.input(|i| i.modifiers), false);
                            *picks = self.pick(l, op.apply(&hits, &group));
                            ui.close();
                        }
                    }
                });
            }
            ui.separator();
        }
        self.cover(ui, l, picks, &hits);
    }
    /// What the effect covers. These buttons are the only way a selection
    /// reaches it.
    fn cover(&self, ui: &mut Ui, l: &mut Layer, picks: &Option<Picks>, hits: &Set) {
        let covered = self.selection(l);
        let whole = !l.selection_cleared() && l.mask.is_empty() && l.pixels.is_none();
        let some = !hits.is_empty();
        let mut button = |on: bool, label: &str, tip: &str| {
            ui.add_enabled(on, Button::new(label).small())
                .on_hover_text(tip)
                .clicked()
        };
        if button(
            !whole && covered != self.layout.all(),
            tr("Everything"),
            tr("Play this effect on every light"),
        ) {
            if self.layout.preview_only() || self.pixels && l.target == Some(self.target) {
                self.set(l, self.layout.all());
            } else {
                l.select_all();
            }
        }
        if button(
            some,
            tr("Only here"),
            tr("Play this effect on the selected lights only"),
        ) && let Some(picks) = picks
        {
            picks.apply(l);
        }
        if button(
            some && !hits.is_subset(&covered),
            tr("Add here"),
            tr("Play this effect on the selected lights too"),
        ) {
            self.set(l, covered.union(hits).copied().collect());
        }
        if button(
            !covered.is_disjoint(hits),
            tr("Turn off here"),
            tr("Turn this effect off on the selected lights. Delete or Backspace"),
        ) {
            self.remove(l, hits);
        }
    }
    fn color(
        &self,
        t: &Timeline,
        cell: &Cell,
        ms: u32,
        battery: Option<u8>,
        press: Option<crate::studio::Press>,
    ) -> Option<Rgb> {
        let z = zone(cell, &self.zones);
        let rank = self.zones.iter().position(|(id, _)| *id == z).unwrap_or(0);
        let peak = preview_level(ms, t.length);
        if t.reactive() {
            t.pixel_with_press(ms, z, self.layout, cell, peak, press)
                .ok()
        } else if t.matrix_layout().is_some() || self.layout.preview_only() {
            t.pixel(ms, z, self.layout, cell, peak).ok()
        } else {
            t.sample(ms, z, rank, battery, peak).ok()
        }
    }
}
/// What the canvas needs to draw for the active device, resolved without
/// drawing so the page shell's quick selections see the same layout.
pub(super) struct Snapshot<'a> {
    target: Output,
    dedicated: bool,
    pid: u16,
    saved: Option<u8>,
    connected: Option<&'a StudioMap>,
    live: Option<(u8, bool)>,
    available: Vec<u8>,
    id: u8,
    items: Vec<(u8, &'static str)>,
}
pub(super) struct Ready<'a> {
    pub(super) id: u8,
    pub(super) map: &'a Layout,
    pub(super) playable: bool,
    pub(super) per_led: bool,
}
impl<'a> Snapshot<'a> {
    fn map(&self, id: u8) -> Option<&'a Layout> {
        self.connected
            .and_then(|m| m.ports.as_ref().filter(|_| m.id == Some(id)))
            .or_else(|| layout::design::find(self.pid, id))
    }
    fn guessed(&self) -> bool {
        self.connected.is_some() && !matches!(self.live, Some((_, true)))
    }
    fn ready(&self, id: u8) -> Option<Ready<'a>> {
        let map = self.map(id)?;
        Some(Ready {
            id,
            map,
            playable: self.live.is_none_or(|(edition, frames)| {
                frames && layout::same_frame_map(self.pid, id, edition)
            }),
            per_led: map.individual_lights() && !self.dedicated,
        })
    }
    fn board(&self, id: u8, offline: Option<Output>) -> Option<Board<'a>> {
        let ready = self.ready(id)?;
        let pixels = ready.per_led
            && (ready.playable || self.saved.is_some() || offline == Some(self.target));
        Some(Board {
            target: self.target,
            id: ready.id,
            layout: ready.map,
            pixels,
            guessed: self.guessed(),
            zones: self.items.clone(),
        })
    }
}
fn snapshot<'a>(
    c: &Canvas,
    t: &Timeline,
    zones: &'a Zones,
    maps: &'a Maps,
    target: Output,
) -> Option<Snapshot<'a>> {
    let dedicated = matches!(target, Output::Mouse | Output::Dock);
    let pid = model(target);
    let saved = saved_layout(t, target);
    let connected = maps.get(&target);
    let offline = if connected.is_none() && !zones.contains_key(&target) {
        offline_zones(target)
    } else {
        None
    };
    let live = connected.and_then(|m| m.id.map(|id| (id, m.frames.is_ok())));
    let available = layout::design::variants(pid)
        .filter(|(_, m)| m.individual_lights())
        .map(|p| p.0)
        .collect::<Vec<_>>();
    let id = saved
        .or(live.map(|x| x.0))
        .or_else(|| c.variants.get(&target).copied())
        .or_else(|| available.first().copied())
        .or_else(|| dedicated.then_some(0))
        .or_else(|| offline.as_ref().and_then(|_| offline_zone_layout(pid)))?;
    let items = zones
        .get(&target)
        .map(|x| x.as_slice())
        .or(offline.as_deref())
        .unwrap_or_else(|| match target {
            Output::Mouse => crate::model::route(pid).model.zones,
            Output::Dock => &[(crate::model::DOCK_ZONE, "Dock")],
            _ => &[],
        })
        .to_vec();
    Some(Snapshot {
        target,
        dedicated,
        pid,
        saved,
        connected,
        live,
        available,
        id,
        items,
    })
}
fn whole_device(target: Option<Output>) -> Layer {
    let mut l = Layer::new(Kind::Static, 1);
    l.target = target;
    l
}
fn chip(cell: &Cell, view: art::View) -> Rect {
    let [x, y, w, h] = cell.bounds.map(f32::from);
    let [w, h] = view.turn.size([w, h]);
    Rect::from_center_size(
        view.point(pos2(x, y)),
        vec2((w * view.scale).max(3.), (h * view.scale).max(3.)),
    )
}

fn display_cells(layout: &Layout, view: art::View) -> Vec<(&Cell, Rect)> {
    let mut cells = layout
        .visible()
        .map(|cell| (cell, chip(cell, view)))
        .collect::<Vec<_>>();
    if layout.rows == 1 && cells.iter().any(|(c, _)| c.key.is_some()) {
        // A keyboard with one row of coarse lighting zones can have
        // overlapping rectangular bounds. Draw smaller targets last
        // to match pointer priority. Never reorder the actual LED map.
        cells.sort_by(|a, b| b.1.area().total_cmp(&a.1.area()));
    }
    cells
}

fn hit_cell<'a>(
    rects: &[(&'a Cell, Rect)],
    art: &art::Drawing<'_>,
    at: Pos2,
    view: art::View,
) -> Option<&'a Cell> {
    rects
        .iter()
        .filter(|(c, r)| art.hit(c.id, *r, at, view))
        // An outer handle can extend over its neighbor. Prefer what is
        // painted under the pointer, then the smaller of two targets.
        .min_by(|a, b| {
            art.on_light(b.0.id, b.1, at, view)
                .cmp(&art.on_light(a.0.id, a.1, at, view))
                .then_with(|| a.1.area().total_cmp(&b.1.area()))
        })
        .map(|(c, _)| *c)
}

fn marquee_hits(
    rects: &[(&Cell, Rect)],
    art: &art::Drawing<'_>,
    marquee: Rect,
    view: art::View,
) -> Set {
    let mut hits: Set = rects
        .iter()
        .filter(|(cell, r)| art.intersects(cell.id, *r, marquee, view))
        .map(|(c, _)| c.id)
        .collect();
    // A small drag inside a single button must not select an oversized
    // handle from the neighboring strip. Keep real edges and all drags
    // spanning more than one foreground target.
    if hits.len() > 1
        && let Some(cell) = hit_cell(rects, art, marquee.center(), view)
        && hits.contains(&cell.id)
        && art.covers(cell.id, chip(cell, view), marquee, view)
    {
        for (other, r) in rects {
            if other.id != cell.id
                && hits.contains(&other.id)
                && !art.crosses(other.id, *r, marquee, view)
            {
                hits.remove(&other.id);
            }
        }
    }
    hits
}

// Default positions span a normalized 2000-point field. Leave enough room
// for both its edge insets and a gap between adjacent default cards.
fn overview_half_extent(extent: f32, count: usize, cap: f32) -> f32 {
    let n = count.max(1) as f32;
    ((extent - 12. - n * 6.) / (2. * (n + 1.))).clamp(1., cap)
}

impl Canvas {
    pub(super) fn display_height(&self, ui: &Ui) -> f32 {
        // Reserve room for the divider, timeline ruler and at least one clip
        // inside the actual center panel, not the entire window.
        // Leave room for the transport controls, ruler and first track.
        let reserve = if ui.available_width() >= 625. {
            144.
        } else {
            184.
        };
        let limit = (ui.available_height() - reserve).clamp(80., 640.);
        self.preview_height
            .unwrap_or(limit.min(520.))
            .clamp(80., limit)
    }

    pub(super) fn origins(&self, t: &Timeline, zones: &Zones) -> BTreeMap<Output, [i16; 2]> {
        let ids = zones
            .keys()
            .copied()
            .chain(t.layers.iter().filter_map(|l| l.target))
            .collect::<BTreeSet<_>>();
        // A previous preview focus is not a physical or offline draft target.
        // Disconnected devices must not skew the default Ambient arrangement.
        crate::studio::ambient::origins(&ids, &t.positions)
    }
    fn arrangement_map<'a>(
        &self,
        target: Output,
        maps: &'a Maps,
        t: &Timeline,
    ) -> Option<&'a Layout> {
        let pid = model(target);
        if let Some(live) = maps.get(&target) {
            return live.ports.as_ref().or_else(|| layout::find(pid, live.id?));
        }
        saved_layout(t, target)
            .or_else(|| self.variants.get(&target).copied())
            .or_else(|| {
                layout::design::variants(pid)
                    .find(|(_, map)| map.individual_lights())
                    .map(|(id, _)| id)
            })
            .or_else(|| offline_zone_layout(pid))
            .and_then(|id| layout::design::find(pid, id))
    }
    // The layout in an imported key selection belongs to the timeline.
    // Move uses live geometry for Ambient. Preview never transfers that
    // selection to different physical keys just because a device arrived.
    fn overview_map<'a>(&self, target: Output, maps: &'a Maps, t: &Timeline) -> Option<&'a Layout> {
        if let Some(id) = saved_layout(t, target) {
            return layout::design::find(model(target), id);
        }
        self.arrangement_map(target, maps, t)
    }
    // Zone-only connections have colors to preview but no key geometry.
    fn zone_overview(
        &self,
        painter: &Painter,
        rect: Rect,
        selected: &Timeline,
        items: &[(u8, &'static str)],
        (position, battery): (u32, Option<u8>),
    ) {
        let peak = preview_level(position, selected.length);
        let colors = items
            .iter()
            .enumerate()
            .filter(|(_, (zone, _))| selected.uses(*zone))
            .filter_map(|(rank, &(zone, _))| {
                selected.sample(position, zone, rank, battery, peak).ok()
            })
            .collect::<Vec<_>>();
        let space = rect.height() - if self.no_names { 8. } else { 26. };
        let step = ((rect.width() - 8.) / colors.len().max(1) as f32).min(32.);
        if step < 2. || space < 2. {
            return;
        }
        let center = rect.center() - vec2(0., if self.no_names { 0. } else { 9. });
        let start = center.x - (colors.len() as f32 - 1.) * step / 2.;
        for (i, rgb) in colors.into_iter().enumerate() {
            let tile = Rect::from_center_size(
                pos2(start + step * i as f32, center.y),
                vec2(step * 0.9, space.min(24.)),
            );
            painter.rect_filled(
                tile,
                3.,
                swatch(rgb).gamma_multiply(selected.level as f32 / 100.),
            );
        }
    }
    pub(super) fn preview<'a>(&self, ui: &Ui, mut scene: Cow<'a, Timeline>) -> Cow<'a, Timeline> {
        if let Some(button) = &self.simulated_buttons
            && scene.button_triggered()
        {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
            scene = Cow::Owned(scene.simulate_buttons(button, Instant::now()));
        }
        if let Some(phases) = &self.preview_phases
            && scene
                .layers
                .iter()
                .any(|l| l.enabled() && l.motion.trigger == Some(crate::studio::Trigger::Random))
        {
            for layer in &mut scene.to_mut().layers {
                layer.choose_random_start(phases);
            }
        }
        scene
    }
    /// Give a desk-wide drop its own target. A miss between two devices
    /// must never turn into an edit of every light with Auto apply on.
    fn all_devices_drop(&mut self, ui: &mut Ui) {
        let dragging = eframe::egui::DragAndDrop::has_payload_of_type::<Kind>(ui.ctx());
        let target = Frame::new()
            .inner_margin(eframe::egui::Margin::symmetric(8, 3))
            .show(ui, |ui| ui.weak(tr("All devices")))
            .response;
        if !dragging {
            return;
        }
        let over = target.dnd_hover_payload::<Kind>().is_some();
        let stroke = if over {
            Stroke::new(2., GREEN)
        } else {
            Stroke::new(1., SOFT)
        };
        ui.painter()
            .rect_stroke(target.rect, 4, stroke, StrokeKind::Inside);
        if over
            && primary_drop(ui)
            && let Some(kind) = target.dnd_release_payload::<Kind>()
        {
            self.dropped = Some((*kind, whole_device(None)));
        }
    }
    fn overview(
        &mut self,
        ui: &mut Ui,
        t: &Timeline,
        zones: &Zones,
        maps: &Maps,
        preview: (u32, Option<u8>),
    ) {
        let (position, battery) = preview;
        let origins = self.origins(t, zones);
        if origins.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let mut show = !self.no_names;
            if ui.checkbox(&mut show, tr("Device names")).changed() {
                self.no_names = !show;
            }
            self.all_devices_drop(ui);
        });
        let drawings = arrange::Drawing::all(t, &origins);
        let n = drawings.len();
        let h = self.display_height(ui);
        self.drawn_preview_height = Some(h);
        let (r, room) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        ui.painter().rect_filled(r, 5, Color32::from_gray(11));
        let mut landing = None;
        let cols = n.min(4);
        let rows = n.div_ceil(cols);
        let half = vec2(
            overview_half_extent(r.width(), cols, 145.),
            overview_half_extent(r.height(), rows, 90.),
        );
        let area = r.shrink2(half + vec2(6., 6.));
        let unit = area.size().max(Vec2::splat(1.)) / 2000.;
        for drawing in drawings {
            let id = drawing.target;
            let xy = drawing.center(t, &origins);
            let at = area.center() + vec2(xy[0] as f32, xy[1] as f32) * unit;
            let rect = Rect::from_center_size(at, half * 2.);
            let handle = ui.interact(rect, ui.id().with(("overview", drawing)), Sense::click());
            let effect = handle.dnd_hover_payload::<Kind>();
            if let Some(kind) = &effect {
                let mut cover = whole_device(Some(id));
                cover.instance = drawing.extra(t);
                // Name its single lights, as All does on the open device.
                let picks = snapshot(self, t, zones, maps, id)
                    .and_then(|s| s.board(s.id, self.offline_keys))
                    .and_then(|b| b.pick(&cover, b.layout.all()));
                landing = Some(picks.map_or(cover, |p| p.cover(**kind)));
            }
            let on = handle.hovered() || effect.is_some();
            ui.painter()
                .rect_filled(rect, 4, Color32::from_gray(if on { 42 } else { 30 }));
            ui.painter().rect_stroke(
                rect,
                4,
                Stroke::new(1., if on { GREEN } else { SOFT }),
                StrokeKind::Inside,
            );
            let painter = ui.painter_at(rect);
            let selected = self.preview(ui, t.selected(id));
            if handle.clicked() && self.overview_map(id, maps, t).is_some() {
                self.focus_target(id);
            }
            let offline = (!zones.contains_key(&id))
                .then(|| offline_zones(id))
                .flatten();
            let items = zones
                .get(&id)
                .map(Vec::as_slice)
                .or(offline.as_deref())
                .unwrap_or_default();
            if let Some(layout) = self.overview_map(id, maps, t) {
                let art = art::for_layout(layout);
                let logical = Rect::from_min_size(
                    Pos2::ZERO,
                    vec2(layout.size[0] as f32, layout.size[1] as f32),
                );
                let bounds = art.bounds().map_or(logical, |r| r.union(logical));
                let turn = drawing.orientation(t);
                let [w, h] = turn.size([bounds.width(), bounds.height()]);
                let size = vec2(w, h);
                let k = ((rect.height() - if self.no_names { 10. } else { 27. }) / size.y)
                    .min((rect.width() - 10.) / size.x)
                    .max(0.);
                if k > 0. {
                    let view = art::View::centered(
                        at - vec2(0., if self.no_names { 0. } else { 9. }),
                        bounds,
                        k,
                        turn,
                    );
                    art.outline(&painter, view);
                    let board = Board {
                        target: id,
                        id: saved_layout(t, id).unwrap_or(0),
                        layout,
                        pixels: layout.individual_lights(),
                        guessed: false,
                        zones: items.to_vec(),
                    };
                    let per_cell = selected.matrix_layout().is_some()
                        || layout.preview_only()
                        || selected.reactive();
                    let mut zone_colors = BTreeMap::new();
                    for (c, r) in display_cells(layout, view) {
                        let evaluate = || {
                            board
                                .color(&selected, c, position, battery, None)
                                .map(|rgb| swatch(rgb).gamma_multiply(selected.level as f32 / 100.))
                                .unwrap_or(SOFT.gamma_multiply(0.4))
                        };
                        let color = if per_cell {
                            evaluate()
                        } else {
                            *zone_colors
                                .entry(zone(c, &board.zones))
                                .or_insert_with(evaluate)
                        };
                        if !art.draw(&painter, c.id, view, color, Stroke::NONE) {
                            painter.rect_filled(r, 1, color);
                        }
                    }
                }
            } else if selected.matrix_layout().is_none() {
                self.zone_overview(&painter, rect, &selected, items, preview);
            }
            if !self.no_names {
                let label = input_line(ui, &drawing.name(), 12., (rect.width() - 8.).max(1.), INK);
                painter.galley(
                    rect.center_bottom() - vec2(label.size().x * 0.5, label.size().y + 5.),
                    label,
                    INK,
                );
            }
            handle.on_hover_text(drawing.name());
        }
        if let Some(cover) = landing
            && primary_drop(ui)
            && let Some(kind) = room.dnd_release_payload::<Kind>()
        {
            self.dropped = Some((*kind, cover));
        }
    }

    fn view(
        &mut self,
        ui: &mut Ui,
        b: &Board<'_>,
        t: &mut Timeline,
        active: usize,
        ms: u32,
        battery: Option<u8>,
    ) {
        let art = art::for_layout(b.layout);
        let rect = Rect::from_min_size(
            Pos2::ZERO,
            vec2(b.layout.size[0] as f32, b.layout.size[1] as f32),
        );
        let bounds = art.bounds().map_or(rect, |r| r.union(rect));
        let turn = t.layers[active]
            .instance
            .map_or_else(|| t.orientation(b.target), |i| i.orientation);
        let [width, height] = turn.size([bounds.width(), bounds.height()]);
        let size = vec2(width, height);
        let w = ui.available_width();
        let h = self.display_height(ui);
        self.drawn_preview_height = Some(h);
        let (frame, response) = ui.allocate_exact_size(vec2(w, h), Sense::click_and_drag());
        let menu_action = canvas_menu(&response, !self.clipboard.is_empty());
        let p = ui.painter_at(frame);
        p.rect_filled(frame, 2, Color32::from_gray(45));
        let panning = self.hand
            || ui.input(|i| i.key_down(Key::Space)) && ui.ctx().memory(|m| m.focused().is_none());
        let base = b.layout.design_size.max(1) as f32 / 4096.;
        self.fit = (((w - 34.) / size.x).min((h - 30.) / size.y) / base).clamp(0.1, 4.);
        let mut zoom = if self.zoom > 0. { self.zoom } else { self.fit };
        if response.hovered() {
            let delta = ui.input(|i| i.zoom_delta());
            if (delta - 1.).abs() > 0.00001
                && let Some(p) = response.hover_pos()
            {
                self.zoom = (zoom * delta).clamp(0.1, 4.);
                let relative = p - frame.center();
                self.pan = relative - (relative - self.pan) * (self.zoom / zoom);
                zoom = self.zoom;
            }
        }
        let primary = primary_pointer(&response);
        let dragging = primary && response.dragged();
        if primary
            && let Some(delta) = drag_step(&response)
            && panning
        {
            self.pan += delta;
            self.drawing = None;
        }
        let k = base * zoom;
        let limit = ((size * k - frame.size()) * 0.5 + Vec2::splat(16.)).max(Vec2::ZERO);
        if response.hovered() && ui.is_enabled() {
            ui.input_mut(|i| {
                if i.modifiers.command {
                    return;
                }
                let mut delta = i.smooth_scroll_delta();
                if i.modifiers.shift || (limit.y == 0. && limit.x > 0.) {
                    delta = vec2(delta.x + delta.y, 0.);
                }
                let next = (self.pan + delta).clamp(-limit, limit);
                if next != self.pan {
                    self.pan = next;
                    i.smooth_scroll_delta = Vec2::ZERO;
                }
            });
        }
        self.pan = self.pan.clamp(-limit, limit);
        let view = art::View::centered(frame.center() + self.pan, bounds, k, turn);
        art.outline(&p, view);
        let rects = display_cells(b.layout, view);
        let hit_at = |pt: Pos2| hit_cell(&rects, &art, pt, view);
        let pointer = edit_position(&response);
        let hot = response.hover_pos().and_then(hit_at);
        let centering =
            self.center && t.layers[active].kind.has_center() && t.layers[active].pixels.is_some();
        if !centering || ui.input(edit_cancelled) {
            self.center = false;
        }
        if centering && !panning && primary {
            if let Some(point) = pointer
                && (response.clicked() || dragging || response.drag_stopped())
            {
                let offset = view.local(point);
                if t.layers[active].motion.canvas_center.is_some() {
                    let pt = t.canvas_point(&t.layers[active], b.layout, [offset.x, offset.y]);
                    t.layers[active].motion.canvas_center =
                        Some(pt.map(|n| n.round().clamp(-1000., 1000.) as i16));
                } else {
                    t.layers[active].motion.center = std::array::from_fn(|i| {
                        (offset[i] * 1000. / rect.size()[i])
                            .round()
                            .clamp(0., 1000.) as u16
                    });
                }
            }
            if response.clicked() || response.drag_stopped() {
                self.center = false;
            }
        }
        let enabled = ui.is_enabled() && !panning && !centering;
        let fill = |c: &Cell| {
            if b.pixels {
                bucket(c, b.layout)
            } else {
                b.layout
                    .visible()
                    .filter(|p| zone(c, &b.zones) == zone(p, &b.zones))
                    .map(|v| v.id)
                    .collect()
            }
        };
        let mut hover = Set::new();
        if enabled && let Some(c) = hot {
            if self.tool == Tool::Bucket || !b.pixels {
                hover = fill(c)
            } else {
                hover.insert(c.id);
            }
        }
        if response.hovered() || dragging {
            ui.ctx().set_cursor_icon(if panning {
                if dragging {
                    CursorIcon::Grabbing
                } else {
                    CursorIcon::Grab
                }
            } else {
                CursorIcon::Crosshair
            });
        }
        let start = primary && (response.drag_started() || response.clicked());
        let layer = &mut t.layers[active];
        if std::mem::take(&mut self.clear) {
            b.remove(layer, &b.picked(&self.picks));
        }
        // Select changes only what is selected. The other tools change the
        // effect.
        let select = self.tool == Tool::Select;
        if enabled
            && start
            && let Some(origin) = ui.input(|i| i.pointer.press_origin()).or(pointer)
        {
            let op = if self.tool == Tool::Clear {
                Op::Remove
            } else {
                Op::from(ui.input(|i| i.modifiers), self.tool == Tool::Pen)
            };
            let initial = if select {
                b.picked(&self.picks)
            } else if op == Op::Remove {
                b.selection(layer)
            } else {
                b.initial(layer)
            };
            self.drawing = Some(StrokeState {
                origin,
                last: origin,
                initial,
                hits: Set::new(),
                op,
            });
        }
        if enabled
            && primary
            && let Some(stroke) = &mut self.drawing
            && let Some(pt) = pointer
        {
            match self.tool {
                Tool::Select => {
                    let marquee = Rect::from_two_pos(stroke.origin, pt);
                    stroke.hits = if marquee.size().length() < 3. {
                        hit_at(pt).map(|c| Set::from([c.id])).unwrap_or_default()
                    } else {
                        p.rect_filled(marquee, 0, Color32::from_rgba_unmultiplied(68, 215, 44, 40));
                        p.rect_stroke(marquee, 0, Stroke::new(1., GREEN), StrokeKind::Inside);
                        marquee_hits(&rects, &art, marquee, view)
                    };
                }
                Tool::Pen | Tool::Clear => {
                    let steps = ((pt - stroke.last).length() / 2.).ceil().clamp(1., 2048.) as usize;
                    for i in 0..=steps {
                        if let Some(cell) = hit_at(stroke.last.lerp(pt, i as f32 / steps as f32)) {
                            stroke.hits.insert(cell.id);
                        }
                    }
                }
                Tool::Bucket => {
                    if let Some(c) = hit_at(pt) {
                        stroke.hits = fill(c);
                    }
                }
                Tool::Move => {}
            }
            stroke.last = pt;
            if select {
                self.picks = b.pick(layer, stroke.op.apply(&stroke.initial, &stroke.hits));
            } else if !stroke.hits.is_empty() {
                b.set(layer, stroke.op.apply(&stroke.initial, &stroke.hits));
            }
        }
        if !primary || !ui.input(|i| i.pointer.primary_down()) {
            self.drawing = None;
        }
        // The other tools show what the effect covers instead.
        let (selected, explicit) = if select {
            (b.picked(&self.picks), true)
        } else {
            (
                b.selection(layer),
                layer.selection_cleared() || layer.pixels.is_some() || !layer.mask.is_empty(),
            )
        };
        // An effect from the list lands on the selected lights, or on the whole
        // device.
        let mut onto_picks = false;
        if response.dnd_hover_payload::<Kind>().is_some() {
            onto_picks = ui
                .input(|i| i.pointer.interact_pos())
                .and_then(hit_at)
                .is_some_and(|c| b.picked(&self.picks).contains(&c.id));
            if !onto_picks {
                p.rect_stroke(frame, 2, Stroke::new(2., GREEN), StrokeKind::Inside);
            }
            if primary_drop(ui)
                && let Some(kind) = response.dnd_release_payload::<Kind>()
            {
                let picks = match &self.picks {
                    Some(picks) if onto_picks => Some(picks.clone()),
                    _ => b.pick(layer, b.layout.all()),
                };
                let cover = picks.map_or_else(|| whole_device(Some(b.target)), |p| p.cover(*kind));
                self.dropped = Some((*kind, cover));
            }
        }
        self.picks_shown = select && !selected.is_empty();
        let scene = self.preview(ui, t.selected(b.target));
        let next = hot
            .filter(|_| enabled && scene.reactive())
            .map(|c| (b.target, c.id));
        if self.hover_key != next {
            self.hover_key = next;
            if let Some((target, id)) = next {
                self.pulse = Some((
                    target,
                    id,
                    Instant::now(),
                    crate::studio::Press::random_color(),
                ));
            }
        }
        let pulse = self.pulse.and_then(|(target, id, start, color)| {
            let age = start.elapsed().as_millis();
            if target != b.target || age >= 2000 || !scene.reactive() {
                return None;
            }
            ui.ctx().request_repaint_after(Duration::from_millis(25));
            Some((
                id,
                crate::studio::Press {
                    age_ms: age as u32,
                    color,
                },
            ))
        });
        for (c, r) in rects {
            if !r.intersects(frame) {
                continue;
            }
            let press = pulse.filter(|(id, _)| *id == c.id).map(|(_, p)| p);
            let color = swatch(b.color(&scene, c, ms, battery, press).unwrap_or_default())
                .gamma_multiply(0.4 + scene.level as f32 * 0.006);
            let active = hover.contains(&c.id);
            let border = if active {
                Stroke::new(2., Color32::WHITE)
            } else if onto_picks && selected.contains(&c.id) {
                Stroke::new(2.5, GREEN)
            } else if explicit && selected.contains(&c.id) {
                Stroke::new(1., GREEN)
            } else {
                Stroke::NONE
            };
            if !art.draw(&p, c.id, view, color, border) {
                p.rect_filled(r, 2, color);
                if border != Stroke::NONE {
                    p.rect_stroke(r, 2, border, StrokeKind::Inside);
                }
            }
            if r.height() > 12.
                && let Some(key) = c.key
            {
                let name = crate::bindings::key_name(key);
                let short = match key {
                    41 => "Esc",
                    42 => "Bk",
                    43 => "Tab",
                    40 | 88 => "Ent",
                    44 => "—",
                    57 => "Caps",
                    70 => "Prt",
                    71 => "Scr",
                    72 => "Pau",
                    73 => "Ins",
                    74 => "Hm",
                    75 => "Pg↑",
                    76 => "Del",
                    77 => "End",
                    78 => "Pg↓",
                    79 => "→",
                    80 => "←",
                    81 => "↓",
                    82 => "↑",
                    83 => "Num",
                    84..=99 => name.strip_prefix("Pad ").unwrap_or(name),
                    224 | 228 => "Ctrl",
                    225 | 229 => "Sh",
                    226 | 230 => "Alt",
                    227 | 231 => "OS",
                    101 => "App",
                    _ => name,
                };
                let mut font = FontId::proportional((r.height() * 0.43).clamp(9., 14.));
                let fits = |s: &str, f: &FontId| {
                    p.layout_no_wrap(s.into(), f.clone(), Color32::WHITE)
                        .size()
                        .x
                        <= r.width() - 3.
                };
                let label = if fits(name, &font) && !matches!(key,79..=82|89..=98) {
                    name
                } else {
                    short
                };
                if !fits(label, &font) {
                    font.size = 9.;
                }
                if label != "?" && fits(label, &font) {
                    let lum =
                        color.r() as u32 * 299 + color.g() as u32 * 587 + color.b() as u32 * 114;
                    p.text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        label,
                        font,
                        if lum >= 118000 {
                            Color32::BLACK
                        } else {
                            Color32::WHITE
                        },
                    );
                }
            }
        }
        if centering {
            let [x, y] = t.local_center(&t.layers[active], b.layout);
            let center = view.point(pos2(x, y));
            for (width, color) in [(3., Color32::BLACK), (1.5, Color32::WHITE)] {
                let pen = Stroke::new(width, color);
                p.circle_stroke(center, 9., pen);
                p.hline(center.x - 14. ..=center.x + 14., center.y, pen);
                p.vline(center.x, center.y - 14. ..=center.y + 14., pen);
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            }
        }
        if let Some(c) = hot
            && !centering
        {
            let label = c
                .key
                .map(crate::bindings::key_name)
                .filter(|s| *s != "?")
                .or_else(|| {
                    b.zones
                        .iter()
                        .find(|p| p.0 == zone(c, &b.zones))
                        .map(|p| tr(p.1))
                })
                .unwrap_or("LED");
            response.on_hover_text(trf!(
                "{0} · Row {1}, column {2}",
                label,
                1 + c.id / 256,
                1 + c.id % 256
            ));
        }
        let hits = if select {
            b.picked(&self.picks)
        } else {
            Set::new()
        };
        if menu_action == Some(CanvasAction::Clear) && !hits.is_empty() {
            b.remove(&mut t.layers[active], &hits);
        } else if let Some(action) = menu_action {
            self.apply_action(action, t, active, b.target);
        }
    }
}
impl Editor {
    /// The board the page shell's quick selections act on; `None` when the
    /// active device has no resolvable layout.
    pub(super) fn quick_board<'a>(
        &mut self,
        zones: &'a Zones,
        maps: &'a Maps,
    ) -> Option<Board<'a>> {
        let layer = &self.draft.layers[self.selected];
        let target = self.canvas.locate(layer, zones)?;
        if self.canvas.tool == Tool::Move
            || self
                .canvas
                .overview_visible(layer.target.is_none() && zones.len() > 1)
        {
            return None;
        }
        let snap = snapshot(&self.canvas, &self.draft, zones, maps, target)?;
        snap.board(snap.id, self.canvas.offline_keys)
    }
    pub(super) fn canvas(&mut self, ui: &mut Ui, zones: &Zones, maps: &Maps, battery: Option<u8>) {
        self.stage(ui, zones, maps, battery);
        if let Some((kind, cover)) = self.canvas.dropped.take() {
            self.place(kind, 0, None, &cover);
        }
    }
    fn stage(&mut self, ui: &mut Ui, zones: &Zones, maps: &Maps, battery: Option<u8>) {
        let c = &mut self.canvas;
        c.input(ui, &mut self.draft, &mut self.selected);
        c.picks_shown = false;
        let target = c.locate(&self.draft.layers[self.selected], zones);
        c.drawn_preview_height = None;
        if target.is_none() && zones.is_empty() {
            caption(
                ui,
                tr("Use Design offline to choose a lighting layout, or connect a device."),
            );
            return;
        }
        let overview = c
            .overview_visible(self.draft.layers[self.selected].target.is_none() && zones.len() > 1);
        if c.tool == Tool::Move {
            c.arrange(ui, &mut self.draft, zones, maps);
            return;
        }
        if overview {
            c.overview(ui, &self.draft, zones, maps, (self.position, battery));
            return;
        }
        let Some(target) = target else { return };
        let Some(snap) = snapshot(c, &self.draft, zones, maps, target) else {
            if maps.get(&target).is_none()
                && !zones.contains_key(&target)
                && offline_zones(target).is_some()
            {
                ui.weak(tr("Offline preview"));
            }
            return;
        };
        let mut id = snap.id;
        if snap.live.is_none() && !snap.dedicated {
            ui.horizontal_wrapped(|ui| {
                ui.weak(tr("Offline preview"));
                if snap.available.len() > 1 {
                    ui.add_enabled_ui(snap.saved.is_none(), |ui| {
                        ComboBox::from_id_salt("layout")
                            .selected_text(layout_name(id))
                            .show_ui(ui, |ui| {
                                for &n in &snap.available {
                                    if ui.selectable_value(&mut id, n, layout_name(n)).clicked() {
                                        c.variants.insert(target, n);
                                        c.reset_view();
                                    }
                                }
                            });
                    });
                }
            });
        }
        // Another layout has other lights.
        c.picks.take_if(|p| (p.target, p.layout) != (target, id));
        let Some(ready) = snap.ready(id) else {
            return;
        };
        if ready.map.preview_only() {
            let mut name = output_name(target).to_owned();
            if !layout::design::preview_only(snap.pid) {
                name = format!("{name} · {}", layout_name(id));
            }
            ui.weak(trf!("{0} supports offline preview only in Studio.", name));
        }
        if ready.per_led
            && !ready.map.preview_only()
            && let Some(issue) = snap.connected.and_then(|m| m.frames.err())
        {
            ui.horizontal_wrapped(|ui| {
                ui.weak(frame_issue(issue));
                if small(ui, tr("Check lighting again")).clicked() {
                    c.retry_lighting = Some(snap.pid);
                }
                // An unverified connected keyboard can still be edited locally.
                // Keep whole-zone selection until the user chooses preview.
                if snap.saved.is_none() && snap.live.is_some() {
                    let mut offline = c.offline_keys == Some(target);
                    if ui.checkbox(&mut offline, tr("Offline preview")).changed() {
                        c.offline_keys = offline.then_some(target);
                        c.reset_view();
                    }
                }
            });
            if snap.saved.is_some() || c.offline_keys == Some(target) {
                ui.colored_label(
                    Color32::LIGHT_RED,
                    tr("Preview only. Could not verify individual LED control."),
                );
            }
        }
        let pixels = ready.per_led
            && (ready.playable || snap.saved.is_some() || c.offline_keys == Some(target));
        let items = &snap.items;
        if !pixels && items.is_empty() {
            return;
        }
        if snap.saved.is_some()
            && !ready.playable
            && let Some((edition, true)) = snap.live
        {
            let message = trf!(
                "Preview only. This effect uses layout {0}. The device reports {1}.",
                layout_name(id),
                layout_name(edition)
            );
            ui.colored_label(Color32::LIGHT_RED, message);
        }
        if !pixels
            && items.len() > 1
            && !ready
                .map
                .visible()
                .any(|cell| items.iter().any(|p| p.0 == cell.region))
        {
            return;
        }
        if generic_keyboard_grid(snap.pid, ready.map) {
            ui.weak(tr("Light positions on this grid are approximate."));
        }
        let board = Board {
            target,
            id,
            layout: ready.map,
            pixels,
            guessed: snap.guessed(),
            zones: items.clone(),
        };
        c.view(
            ui,
            &board,
            &mut self.draft,
            self.selected,
            self.position,
            battery,
        );
    }
}

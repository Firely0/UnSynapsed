//! Editing is local to the draft. The device canvas never opens a transport.
use super::*;
use crate::studio::layout::{self, Cell, GROUPS, Layout, Selection};
use std::collections::BTreeSet;

pub(super) type Maps = BTreeMap<Output, (u8, bool, Option<Layout>)>;
type Set = BTreeSet<u16>;

#[cfg(test)]
mod tests;
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Tool {
    #[default]
    Select,
    Pen,
    Bucket,
    Move,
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
#[derive(Default)]
pub(super) struct Canvas {
    // Preview only the canvas pointer. No keyboard input in the editor.
    pulse: Option<(Output, u16, Instant, Rgb)>,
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
    pub(super) rename: bool,
    clipboard: Vec<Layer>,
    pub(super) save: bool,
    notice: String,
}
fn model(t: Output) -> u16 {
    match t {
        Output::Product(id) => id,
        Output::Mouse => crate::model::WIRED,
        Output::Dock => crate::model::DOCK,
    }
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
        if !ui.is_enabled()
            || ui.ctx().memory(|m| m.focused().is_some())
            || ui.input(|i| i.pointer.any_down())
        {
            return;
        }
        let ctrl = Modifiers::COMMAND;
        let both = ctrl | Modifiers::SHIFT;
        let key = |m, k| ui.input_mut(|i| i.consume_key(m, k));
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
        if (key(Modifiers::NONE, Key::Delete) || key(Modifiers::NONE, Key::Backspace))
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
        if (all
            || key(ctrl, Key::V)
            || ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Paste(_)))))
            && !self.clipboard.is_empty()
        {
            let target = &t.layers[*active];
            let count = if all { self.clipboard.len() } else { 1 };
            if t.layers.len() - 1 + count <= 32 {
                let layers = self
                    .clipboard
                    .iter()
                    .take(count)
                    .cloned()
                    .map(|mut l| {
                        l.folder = target.folder.clone();
                        l.target = target.target;
                        l.mask = target.mask.clone();
                        l.pixels = target.pixels.clone();
                        l.end = l.end.min(t.length);
                        l.start = l.start.min(l.end - 1);
                        l
                    })
                    .collect::<Vec<_>>();
                t.layers.splice(*active..=*active, layers);
                self.notice = "Pasted onto selection".into();
            } else {
                self.notice = "A timeline can contain up to 32 layers.".into();
            }
        }
    }

    pub(super) fn reset_view(&mut self) {
        self.zoom = 0.;
        self.fit = 0.;
        self.pan = Vec2::ZERO;
        self.drawing = None;
    }

    fn choose(&mut self, ui: &mut Ui, l: &mut Layer, zones: &Zones) -> Option<Output> {
        let old = l.target;
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Device"));
            ComboBox::from_id_salt("layer-output")
                .width(230.)
                .truncate()
                .selected_text(l.target.map_or(tr("All devices"), output_name))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut l.target, None, tr("All devices"));
                    if l.target.is_none() && zones.len() > 1 {
                        ui.menu_button(tr("Show on canvas"), |ui| {
                            for &t in zones.keys() {
                                if layout::variants(model(t)).next().is_some()
                                    && ui
                                        .selectable_value(
                                            &mut self.current,
                                            Some(t),
                                            output_name(t),
                                        )
                                        .clicked()
                                {
                                    self.reset_view();
                                    ui.close();
                                }
                            }
                        });
                    }
                    for &t in zones.keys() {
                        ui.selectable_value(&mut l.target, Some(t), output_name(t));
                    }
                });
            crate::ui::style::editable_menu(ui, tr("Design offline"), |ui| {
                ui.add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text(tr("Find a lighting layout"))
                        .desired_width(250.),
                );
                let filter = self.search.trim().to_lowercase();
                let mut models = layout::models()
                    .map(Output::model)
                    .filter(|t| {
                        !zones.contains_key(t)
                            && (output_name(*t).to_lowercase().contains(&filter)
                                || t.name().to_lowercase().contains(&filter))
                            && (matches!(t, Output::Mouse | Output::Dock)
                                || layout::variants(model(*t)).any(|(_, m)| m.frames))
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
                l.mask.clear();
                l.pixels = None;
            }
        });
        let target = l
            .target
            .or_else(|| self.current.filter(|v| zones.contains_key(v)))
            .or_else(|| {
                zones
                    .keys()
                    .find(|t| layout::variants(model(**t)).next().is_some())
                    .copied()
            });
        if self.current != target {
            self.current = target;
            self.reset_view();
        }
        target
    }

    fn tools(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            for (tool, name, tip) in [
                (
                    Tool::Select,
                    tr("Select"),
                    tr("S · Drag a box or Ctrl-click individual lights"),
                ),
                (
                    Tool::Pen,
                    tr("Pen"),
                    tr("P · Draw onto lights. Alt-drag to erase"),
                ),
                (
                    Tool::Bucket,
                    tr("Bucket"),
                    tr("B · Fill the highlighted group"),
                ),
                (
                    Tool::Move,
                    tr("Move"),
                    tr("M · Arrange devices to direct traveling effects"),
                ),
            ] {
                if ui
                    .selectable_label(!self.hand && self.tool == tool, name)
                    .on_hover_text(tip)
                    .clicked()
                {
                    self.tool = tool;
                    self.hand = false;
                }
            }
            ui.separator();
            if self.tool != Tool::Move {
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
                    .on_hover_text(tr("Actual size · Ctrl + F"))
                    .clicked()
                {
                    self.reset_view();
                    self.zoom = 1.;
                }
                if small(ui, "+").clicked() {
                    self.zoom = steps.into_iter().find(|&s| s > zoom + 0.001).unwrap_or(4.);
                }
                if small(ui, tr("Fit"))
                    .on_hover_text(tr("Fit to canvas · Ctrl + Shift + F"))
                    .clicked()
                {
                    self.reset_view();
                }
                ui.toggle_value(&mut self.hand, tr("Pan"))
                    .on_hover_text(tr("Space + drag to pan · Ctrl + wheel to zoom"));
            }
            if !self.notice.is_empty() && ui.small_button(notice(&self.notice)).clicked() {
                self.notice.clear();
            }
        });
    }
}
struct Board<'a> {
    target: Output,
    id: u8,
    layout: &'a Layout,
    pixels: bool,
    zones: &'a [(u8, &'static str)],
}
impl Board<'_> {
    fn initial(&self, l: &Layer) -> Set {
        if self.pixels {
            l.pixels.as_ref().map_or_else(Set::new, |p| p.cells.clone())
        } else {
            self.layout
                .visible()
                .filter(|c| l.mask.contains(&zone(c, self.zones)))
                .map(|c| c.id)
                .collect()
        }
    }
    fn selection(&self, l: &Layer) -> Set {
        if l.mask.is_empty() && l.pixels.is_none() {
            self.layout.all()
        } else if !l.mask.is_empty() {
            self.layout
                .visible()
                .filter(|c| l.mask.contains(&zone(c, self.zones)))
                .map(|c| c.id)
                .collect()
        } else {
            self.initial(l)
        }
    }
    fn set(&self, l: &mut Layer, cells: Set) {
        if self.pixels
            && l.kind == Kind::Reactive
            && !cells.is_empty()
            && cells == self.layout.all()
        {
            // Selecting All should restore the native preset path.
            l.pixels = None;
            l.mask.clear();
        } else if self.pixels {
            l.pixels = Some(Selection {
                layout: self.id,
                cells,
            });
            l.mask.clear();
        } else {
            let mask = self
                .layout
                .visible()
                .filter(|c| cells.contains(&c.id))
                .map(|c| zone(c, self.zones))
                .filter(|&id| id != 0)
                .collect::<BTreeSet<_>>();
            if mask.is_empty() {
                return;
            }
            l.pixels = None;
            l.mask = mask;
        }
        l.target = Some(self.target);
    }
    fn quick(&self, ui: &mut Ui, l: &mut Layer) {
        let bits = self.layout.visible().fold(0, |bits, c| bits | c.groups);
        if !self.pixels {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let all = self.layout.all();
            let n = self.selection(l).len();
            ui.label(trf!("{0} / {1} lights", n, all.len()));
            if small(ui, tr("All")).clicked() {
                self.set(l, all.clone())
            }
            if small(ui, tr("Invert")).clicked() {
                self.set(l, all.difference(&self.selection(l)).copied().collect())
            }
            if bits != 0 {
                ui.menu_button(tr("Quick selections"), |ui| {
                    for (i, &label) in GROUPS.iter().enumerate() {
                        if bits & (1 << i) != 0 && ui.button(label).clicked() {
                            let hits = self
                                .layout
                                .visible()
                                .filter(|c| c.groups & (1 << i) != 0)
                                .map(|c| c.id)
                                .collect();
                            self.set(
                                l,
                                Op::from(ui.input(|i| i.modifiers), false)
                                    .apply(&self.initial(l), &hits),
                            );
                            ui.close();
                        }
                    }
                });
            }
        });
    }
    fn color(
        &self,
        t: &Timeline,
        cell: &Cell,
        ms: u32,
        battery: Option<u8>,
        press: Option<crate::studio::Press>,
    ) -> Option<Rgb> {
        let z = zone(cell, self.zones);
        let rank = self.zones.iter().position(|(id, _)| *id == z).unwrap_or(0);
        if t.reactive() {
            t.pixel_with_press(ms, z, self.layout, cell, 0., press).ok()
        } else if t.matrix_layout().is_some() {
            t.pixel(ms, z, self.layout, cell, 0.).ok()
        } else {
            t.sample(ms, z, rank, battery, 0.).ok()
        }
    }
}
fn chip(cell: &Cell, r: Rect, scale: f32) -> Rect {
    let [x, y, w, h] = cell.bounds.map(f32::from);
    Rect::from_center_size(
        r.min + vec2(x, y) * scale,
        vec2((w * scale).max(3.), (h * scale).max(3.)),
    )
}

impl Canvas {
    fn arrange(&mut self, ui: &mut Ui, t: &mut Timeline, zones: &Zones) {
        let mut ids = zones
            .keys()
            .copied()
            .chain(t.layers.iter().filter_map(|l| l.target))
            .collect::<BTreeSet<_>>();
        ids.extend(self.current);
        let n = ids.len();
        if n == 0 {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if small(ui, tr("Reset positions")).clicked() {
                t.positions.clear();
            }
            let mut show = !self.no_names;
            if ui.checkbox(&mut show, tr("Device names")).changed() {
                self.no_names = !show;
            }
            ui.weak(tr("Drag devices to set the path of waves and ripples."));
        });
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 285.), Sense::hover());
        ui.painter().rect_filled(r, 5, Color32::from_gray(11));
        let mut origins = BTreeMap::new();
        let cols = n.min(4);
        let rows = n.div_ceil(cols);
        let half = vec2(
            (r.width() / cols as f32 * 0.44).min(94.),
            (r.height() / rows as f32 * 0.44).min(38.),
        );
        let area = r.shrink2(half + vec2(6., 6.));
        let unit = area.size().max(Vec2::splat(1.)) / 2000.;
        for (rank, id) in ids.into_iter().enumerate() {
            let axis =
                |i: usize, count: usize| (((i as f32 + 0.5) / count as f32 - 0.5) * 2000.) as i16;
            origins.insert(
                id,
                t.positions
                    .get(&id)
                    .copied()
                    .unwrap_or([axis(rank % cols, cols), axis(rank / cols, rows)]),
            );
        }
        for (&id, &xy) in &origins {
            let at = area.center() + vec2(xy[0] as f32, xy[1] as f32) * unit;
            let rect = Rect::from_center_size(at, half * 2.);
            let handle = ui.interact(
                rect,
                ui.id().with(("move-device", id)),
                Sense::click_and_drag(),
            );
            if handle.dragged()
                && let Some(p) = handle.interact_pointer_pos()
            {
                let pos = (area.clamp(p) - area.center()) / unit;
                if t.positions.is_empty() {
                    t.positions = origins.clone();
                }
                t.positions
                    .insert(id, [pos.x.round() as i16, pos.y.round() as i16]);
            }
            let on = handle.hovered() || handle.dragged();
            ui.painter()
                .rect_filled(rect, 4, Color32::from_gray(if on { 42 } else { 30 }));
            ui.painter().rect_stroke(
                rect,
                4,
                Stroke::new(1., if on { GREEN } else { SOFT }),
                StrokeKind::Inside,
            );
            let painter = ui.painter_at(rect);
            if let Some((_, layout)) = layout::variants(model(id)).next() {
                let size = vec2(layout.size[0] as f32, layout.size[1] as f32);
                let k = ((rect.height() - if self.no_names { 10. } else { 27. }) / size.y)
                    .min((rect.width() - 10.) / size.x)
                    .max(0.);
                if k > 0. {
                    let b = Rect::from_center_size(
                        at - vec2(0., if self.no_names { 0. } else { 9. }),
                        size * k,
                    );
                    for c in layout.visible() {
                        painter.rect_filled(chip(c, b, k), 1, GREEN.gamma_multiply(0.8));
                    }
                }
            }
            if !self.no_names {
                let max = ((rect.width() - 8.) / 7.5).max(0.) as usize;
                let text = if output_name(id).chars().count() <= max {
                    output_name(id).to_owned()
                } else {
                    format!(
                        "{}…",
                        output_name(id)
                            .chars()
                            .take(max.saturating_sub(1))
                            .collect::<String>()
                    )
                };
                painter.text(
                    rect.center_bottom() - vec2(0., 5.),
                    Align2::CENTER_BOTTOM,
                    text,
                    FontId::proportional(12.),
                    INK,
                );
            }
            handle
                .on_hover_cursor(if on && ui.input(|i| i.pointer.primary_down()) {
                    CursorIcon::Grabbing
                } else {
                    CursorIcon::Grab
                })
                .on_hover_text(output_name(id));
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
        b.quick(ui, &mut t.layers[active]);
        let art = art::get(b.layout.outline);
        let rect = Rect::from_min_size(
            Pos2::ZERO,
            vec2(b.layout.size[0] as f32, b.layout.size[1] as f32),
        );
        let bounds = art.bounds.map_or(rect, |r| r.union(rect));
        let size = bounds.size();
        let w = ui.available_width();
        let h = (ui.ctx().content_rect().height() - 540.).clamp(246., 415.);
        let (frame, response) = ui.allocate_exact_size(vec2(w, h), Sense::click_and_drag());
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
        if panning && response.dragged() {
            self.pan += response.drag_delta();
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
        let map = Rect::from_center_size(frame.center() + self.pan, size * k)
            .translate(-bounds.min.to_vec2() * k);
        let view = art::View {
            origin: map.min,
            scale: k,
        };
        art.outline(&p, view);
        let rects = b
            .layout
            .visible()
            .map(|cell| (cell, chip(cell, map, k)))
            .collect::<Vec<_>>();
        let hit_at = |pt: Pos2| {
            rects
                .iter()
                .filter(|(c, r)| art.hit(c.id, *r, pt, view))
                .min_by(|a, b| a.1.area().total_cmp(&b.1.area()))
                .map(|(c, _)| *c)
        };
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let hot = response.hover_pos().and_then(hit_at);
        let centering =
            self.center && t.layers[active].kind.has_center() && t.layers[active].pixels.is_some();
        if !centering || ui.input(|i| i.key_pressed(Key::Escape)) {
            self.center = false;
        }
        if centering && !panning {
            if let Some(point) = response.interact_pointer_pos()
                && (response.clicked() || response.dragged())
            {
                let offset = (point - map.min) / k;
                t.layers[active].motion.center = std::array::from_fn(|i| {
                    (offset[i] * 1000. / rect.size()[i])
                        .round()
                        .clamp(0., 1000.) as u16
                });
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
                    .filter(|p| zone(c, b.zones) == zone(p, b.zones))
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
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(if panning {
                if response.dragged() {
                    CursorIcon::Grabbing
                } else {
                    CursorIcon::Grab
                }
            } else {
                CursorIcon::Crosshair
            });
        }
        let start = response.drag_started_by(PointerButton::Primary)
            || response.clicked_by(PointerButton::Primary);
        let layer = &mut t.layers[active];
        if enabled
            && start
            && let Some(origin) = ui.input(|i| i.pointer.press_origin()).or(pointer)
        {
            let op = Op::from(ui.input(|i| i.modifiers), self.tool == Tool::Pen);
            let initial = if op == Op::Remove {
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
                        rects
                            .iter()
                            .filter(|(_, r)| r.intersects(marquee))
                            .map(|(c, _)| c.id)
                            .collect()
                    };
                }
                Tool::Pen => {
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
            if !stroke.hits.is_empty() {
                b.set(layer, stroke.op.apply(&stroke.initial, &stroke.hits));
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.drawing = None;
        }
        let selected = b.selection(layer);
        let explicit = layer.pixels.is_some() || !layer.mask.is_empty();
        let scene = t.selected(b.target);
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
            let [x, y] = t.layers[active].motion.center;
            let center =
                map.min + vec2(x as f32 * rect.width(), y as f32 * rect.height()) * (k / 1000.);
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
                        .find(|p| p.0 == zone(c, b.zones))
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
    }
}
impl Editor {
    pub(super) fn canvas(&mut self, ui: &mut Ui, zones: &Zones, maps: &Maps, battery: Option<u8>) {
        let c = &mut self.canvas;
        c.input(ui, &mut self.draft, &mut self.selected);
        let target = c.choose(ui, &mut self.draft.layers[self.selected], zones);
        c.tools(ui);
        if target.is_none() && zones.is_empty() {
            caption(
                ui,
                tr("Use Design offline to choose a lighting layout, or connect a device."),
            );
            return;
        }
        if c.tool == Tool::Move {
            c.arrange(ui, &mut self.draft, zones);
            return;
        }
        let Some(target) = target else { return };
        let dedicated = matches!(target, Output::Mouse | Output::Dock);
        let pid = model(target);
        let saved = self
            .draft
            .layers
            .iter()
            .find(|l| l.target == Some(target) && l.pixels.is_some())
            .and_then(|l| l.pixels.as_ref().map(|p| p.layout));
        let live = maps.get(&target).map(|(id, live, _)| (*id, *live));
        let available = layout::variants(pid)
            .filter(|(_, m)| m.frames)
            .map(|p| p.0)
            .collect::<Vec<_>>();
        let Some(mut id) = saved
            .or(live.map(|x| x.0))
            .or_else(|| c.variants.get(&target).copied())
            .or_else(|| available.first().copied())
            .or_else(|| dedicated.then_some(0))
        else {
            return;
        };
        if live.is_none() && !dedicated {
            ui.horizontal_wrapped(|ui| {
                ui.weak(tr("Offline preview"));
                if available.len() > 1 {
                    ui.add_enabled_ui(saved.is_none(), |ui| {
                        ComboBox::from_id_salt("layout")
                            .selected_text(format!("{} ({id})", tr(locale(id))))
                            .show_ui(ui, |ui| {
                                for &n in &available {
                                    if ui
                                        .selectable_value(
                                            &mut id,
                                            n,
                                            format!("{} ({n})", tr(locale(n))),
                                        )
                                        .clicked()
                                    {
                                        c.variants.insert(target, n);
                                        c.reset_view();
                                    }
                                }
                            });
                    });
                }
            });
        }
        let Some(map) = maps
            .get(&target)
            .and_then(|(layout_id, _, m)| m.as_ref().filter(|_| id == *layout_id))
            .or_else(|| layout::find(pid, id))
        else {
            return;
        };
        let pixels =
            map.frames && !dedicated && (live.is_none_or(|v| v == (id, true)) || saved == Some(id));
        let items = zones
            .get(&target)
            .map(|x| x.as_slice())
            .unwrap_or_else(|| match target {
                Output::Mouse => crate::model::route(pid).model.zones,
                Output::Dock => &[(crate::model::DOCK_ZONE, "Dock")],
                _ => &[],
            });
        if !pixels && items.is_empty() {
            return;
        }
        if saved.is_some() && live.is_some_and(|x| x != (id, true)) {
            ui.colored_label(Color32::LIGHT_RED,tr("This layout is preview only. The connected device cannot play its saved LED selection."));
        }
        if !pixels
            && items.len() > 1
            && !map.visible().any(|c| items.iter().any(|p| p.0 == c.region))
        {
            return;
        }
        let board = Board {
            target,
            id,
            layout: map,
            pixels,
            zones: items,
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

//! Layer list and effect palette. Dragging a folder moves all of its clips.
use super::*;
use crate::studio::Folder;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Rack {
    pub(super) closed: BTreeSet<String>,
    pub(super) rename: Option<(String, String)>,
    pub(super) width: f32,
    /// Height of the effects list. None fits every effect.
    pub(super) effects: Option<u16>,
    /// Height of the buttons below the layers in the last frame.
    pub(super) buttons: f32,
    pub(super) open_ambient: bool,
}
#[derive(Clone, Copy, Default, PartialEq)]
struct Entry {
    index: usize,
    folder: bool,
}
enum Action {
    Toggle,
    Rename,
    Change(Kind),
    Duplicate,
    Delete,
    Ungroup,
    Leave,
    Drop(Entry, bool),
    Add(Kind, bool),
}
fn choices() -> impl Iterator<Item = Kind> {
    Kind::ALL
        .into_iter()
        .filter(|&k| k != Kind::Audio || crate::meter::AVAILABLE)
}
/// Synapse's ADD EFFECT tile order. `None` is the live Ambient tile: it opens
/// the Ambient editor and is never a persisted `Kind`.
const TILES: [Option<Kind>; 11] = [
    None,
    Some(Kind::Audio),
    Some(Kind::Breathing),
    Some(Kind::Fire),
    Some(Kind::Reactive),
    Some(Kind::Ripple),
    Some(Kind::Spectrum),
    Some(Kind::Starlight),
    Some(Kind::Static),
    Some(Kind::Wave),
    Some(Kind::Wheel),
];
/// Effects outside Synapse's eleven, kept behind the More effects disclosure.
const MORE: [Kind; 3] = [Kind::Gradient, Kind::Tidal, Kind::Battery];
fn badge(p: &Painter, center: Pos2, kind: Kind) {
    let col = match kind {
        Kind::Fire => [255, 97, 35],
        Kind::Tidal => [60, 173, 241],
        Kind::Audio => [253, 196, 61],
        Kind::Static => [74, 220, 53],
        Kind::Breathing => [159, 110, 255],
        Kind::Battery => [75, 204, 118],
        Kind::Starlight => [255, 227, 107],
        Kind::Wave => [35, 214, 206],
        Kind::Reactive => [123, 241, 112],
        Kind::Ripple => [107, 150, 238],
        Kind::Gradient => [237, 76, 158],
        Kind::Spectrum => [219, 115, 216],
        Kind::Wheel => [254, 143, 91],
    };
    p.circle_filled(center, 7., swatch(col).gamma_multiply(0.25));
    let stroke = Stroke::new(1.4, swatch(col));
    match kind {
        Kind::Static => {
            p.circle_filled(center, 4.5, swatch(col));
        }
        Kind::Reactive => {
            p.rect_stroke(
                Rect::from_center_size(center, vec2(9., 9.)),
                2,
                stroke,
                StrokeKind::Inside,
            );
            p.circle_filled(center, 1.7, swatch(col));
        }
        Kind::Ripple | Kind::Breathing => {
            for r in [2., 6.] {
                p.circle_stroke(center, r, stroke);
            }
        }
        Kind::Audio | Kind::Gradient | Kind::Battery => {
            for i in -1..=1 {
                let h = if kind == Kind::Audio {
                    5. - (i as f32).abs() * 3.
                } else {
                    3. + i as f32 * 1.5
                };
                p.vline(
                    center.x + i as f32 * 4.,
                    center.y - h..=center.y + h,
                    stroke,
                );
            }
        }
        Kind::Wave | Kind::Tidal => {
            for n in -1..=1 {
                let pos = center + vec2(0., n as f32 * 3.8);
                p.add(Shape::line(
                    vec![
                        pos + vec2(-6., 0.),
                        pos + vec2(-3., -1.4),
                        pos + vec2(3., 1.4),
                        pos + vec2(6., 0.),
                    ],
                    stroke,
                ));
            }
        }
        Kind::Wheel | Kind::Starlight | Kind::Fire | Kind::Spectrum => {
            for i in 0..6 {
                let a = std::f32::consts::TAU * i as f32 / 6.;
                p.line_segment([center, center + Vec2::angled(a) * 6.], stroke);
            }
        }
    }
}
/// The effect under the pointer while it is dragged.
fn ghost(ui: &Ui, kind: Kind, name: &str) {
    let Some(at) = ui.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    let p = ui
        .ctx()
        .layer_painter(LayerId::new(Order::Tooltip, Id::new("effect-drag")));
    let name = p.layout_no_wrap(name.to_owned(), FontId::proportional(13.), INK);
    let r = Rect::from_min_size(at + vec2(10., 6.), vec2(name.size().x + 34., 28.));
    p.rect_filled(r, 6, Color32::from_gray(52));
    badge(&p, r.left_center() + vec2(14., 0.), kind);
    p.galley(r.left_center() + vec2(26., -name.size().y / 2.), name, INK);
}
fn eye(ui: &Ui, rect: Rect, visible: bool) {
    let p = ui.painter();
    let c = rect.center();
    let color = if visible { INK } else { SOFT };
    p.add(Shape::ellipse_stroke(
        c,
        vec2(7., 4.5),
        Stroke::new(1.4, color),
    ));
    p.circle_filled(c, 2., color);
    if !visible {
        line(ui, c - vec2(7., 7.), c + vec2(7., 7.), SOFT);
    }
}
/// The options menu of one layer row. Opened both by right-clicking the row
/// and by its per-row misc button.
fn row_menu(
    ui: &mut Ui,
    item: Entry,
    t: &Timeline,
    layer: &Layer,
    count: usize,
    action: &mut Option<Action>,
) {
    if ui.button(tr("Rename")).clicked() {
        *action = Some(Action::Rename);
    }
    if !item.folder {
        ui.menu_button(tr("Change effect"), |ui| {
            for kind in choices() {
                if ui
                    .selectable_label(kind == layer.kind, effect_label(kind))
                    .clicked()
                {
                    *action = Some(Action::Change(kind));
                    ui.close();
                }
            }
        });
    }
    if ui
        .add_enabled(t.layers.len() + count <= 32, Button::new(tr("Duplicate")))
        .clicked()
    {
        *action = Some(Action::Duplicate);
    }
    if item.folder {
        if ui.button(tr("Ungroup")).clicked() {
            *action = Some(Action::Ungroup);
        }
    } else if layer.folder.is_some() && ui.button(tr("Move out of folder")).clicked() {
        *action = Some(Action::Leave);
    }
    ui.separator();
    if ui
        .add_enabled(count < t.layers.len(), Button::new(tr("Delete")))
        .clicked()
    {
        *action = Some(Action::Delete);
    }
}
fn row(
    ui: &mut Ui,
    item: Entry,
    t: &Timeline,
    selected: usize,
    rack: &mut Rack,
) -> (bool, Option<Action>) {
    let i = item.index;
    let layer = &t.layers[i];
    let group = layer.folder.as_ref();
    let count = if item.folder {
        t.folder_range(i).len()
    } else {
        1
    };
    let name: &str = if item.folder {
        &group.unwrap().name
    } else {
        layer_label(layer)
    };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::hover());
    let eye_rect = Rect::from_min_size(r.min, vec2(30., r.height()));
    let menu_rect = Rect::from_min_size(pos2(r.right() - 28., r.top()), vec2(28., r.height()));
    let mut area = r;
    area.min.x = eye_rect.right();
    area.max.x = menu_rect.left();
    let body = ui.interact(area, ui.id().with("layer"), Sense::click_and_drag());
    let visible = ui.interact(eye_rect, ui.id().with("visible"), Sense::click());
    let active = selected == i && !item.folder;
    let color = if active {
        GREEN
    } else if !item.folder && !layer.enabled() {
        SOFT
    } else {
        INK
    };
    let p = ui.painter();
    p.rect_filled(
        r,
        0,
        if active {
            Color32::from_rgb(31, 72, 27)
        } else if body.hovered() || visible.hovered() || ui.rect_contains_pointer(menu_rect) {
            Color32::from_gray(51)
        } else {
            BG
        },
    );
    let on = if item.folder {
        group.unwrap().visible
    } else {
        layer.editor_visible()
    };
    eye(ui, eye_rect, on);
    let mut action = visible
        .on_hover_text(if on { tr("Hide") } else { tr("Show") })
        .clicked()
        .then_some(Action::Toggle);
    let mut start = area.left_center() + vec2(12., 0.);
    if item.folder {
        let v = if rack.closed.contains(name) {
            Vec2::X
        } else {
            Vec2::Y
        };
        let n = vec2(-v.y, v.x);
        p.add(Shape::convex_polygon(
            vec![
                start - v * 3. + n * 5.,
                start - v * 3. - n * 5.,
                start + v * 4.,
            ],
            color,
            Stroke::NONE,
        ));
    } else {
        if group.is_some() {
            start.x += 16.;
        }
        badge(p, start, layer.kind);
    }
    let galley = input_line(ui, name, 14., area.right() - start.x - 16., color);
    p.galley(start + vec2(15., -galley.size().y / 2.), galley, color);
    if body.double_clicked() && !item.folder {
        action = Some(Action::Rename);
    }
    if body.clicked() && item.folder && !rack.closed.remove(name) {
        rack.closed.insert(name.to_owned());
    }
    if primary_pointer(&body) {
        body.dnd_set_drag_payload(item);
    }
    let entry = body.dnd_hover_payload::<Entry>().filter(|e| **e != item);
    let effect = body.dnd_hover_payload::<Kind>();
    if entry.is_some() || effect.is_some() {
        let below = ui.input(|i| i.pointer.hover_pos().is_some_and(|p| p.y > r.center().y));
        let y = if below { r.bottom() - 1. } else { r.top() + 1. };
        line(ui, pos2(r.left(), y), pos2(r.right(), y), GREEN);
        let clip = ui.clip_rect();
        if r.top() < clip.top() + 8. || r.bottom() > clip.bottom() - 8. {
            ui.scroll_to_rect(r.expand(16.), None);
        }
        if primary_drop(ui) {
            if let Some(entry) = entry
                && body.dnd_release_payload::<Entry>().is_some()
            {
                action = Some(Action::Drop(*entry, below));
            }
            if let Some(kind) = effect
                && body.dnd_release_payload::<Kind>().is_some()
            {
                action = Some(Action::Add(*kind, below));
            }
        }
    }
    let select = !item.folder && (body.clicked() || body.secondary_clicked());
    body.context_menu(|ui| {
        row_menu(ui, item, t, layer, count, &mut action);
        if action.is_some() {
            ui.close();
        }
    });
    let mut picked = None;
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(menu_rect)
            .layout(Layout::centered_and_justified(Direction::LeftToRight)),
        |ui| {
            // Default button padding would expand this 28 px menu, widening
            // the following tile grid past the panel clip.
            let padding = ui.spacing().button_padding;
            ui.spacing_mut().button_padding.x = 2.;
            ui.menu_button("•••", |ui| {
                ui.spacing_mut().button_padding = padding;
                row_menu(ui, item, t, layer, count, &mut picked);
            })
            .response
            .on_hover_text(tr("Options"));
        },
    );
    if picked.is_some() {
        action = picked;
    }
    body.on_hover_text(trf!(
        "{0} · Drag to reorder or right-click for options",
        name
    ));
    (select, action)
}
/// Where something dropped on this row goes, and in which folder.
fn beside(item: Entry, below: bool, group: Option<Folder>) -> (usize, Option<Folder>) {
    match (item.folder, below) {
        (true, false) => (item.index, None),
        (true, true) => (item.index, group),
        (false, _) => (item.index + usize::from(below), group),
    }
}
impl Editor {
    /// What a new effect covers: the selected lights, or else the same as the
    /// selected layer.
    fn coverage(&self, kind: Kind) -> Layer {
        match &self.canvas.picks {
            Some(picks) => picks.cover(kind),
            None => self.draft.layers[self.selected].clone(),
        }
    }
    /// Add an effect at this place in the list, for the lights of `cover`.
    pub(super) fn place(&mut self, kind: Kind, at: usize, folder: Option<Folder>, cover: &Layer) {
        if self.draft.layers.len() >= 32 {
            return;
        }
        if let Some(f) = &folder {
            self.rack.closed.remove(&f.name);
        }
        let mut l = Layer::new(kind, self.draft.length);
        l.copy_selection(cover);
        l.folder = folder;
        self.draft.layers.insert(at, l);
        self.selected = at;
    }
    fn act(&mut self, item: Entry, action: Action) {
        let i = item.index;
        let t = &mut self.draft;
        let range = if item.folder {
            t.folder_range(i)
        } else {
            i..i + 1
        };
        let group = t.layers[i].folder.clone();
        match action {
            Action::Drop(src, below) => {
                if src.index >= t.layers.len() {
                    return;
                }
                let moved = if src.folder {
                    t.folder_range(src.index)
                } else {
                    src.index..src.index + 1
                };
                let (gap, into) = if src.folder {
                    let other = t.folder_range(i);
                    if moved == other {
                        return;
                    }
                    (
                        if below { other.end } else { other.start },
                        t.layers[src.index].folder.clone(),
                    )
                } else {
                    beside(item, below, group)
                };
                if let Some(f) = &into {
                    self.rack.closed.remove(&f.name);
                }
                self.selected = t.move_layers(moved, gap, into);
            }
            Action::Add(kind, below) => {
                let (at, into) = beside(item, below, group);
                self.place(kind, at, into, &self.coverage(kind));
            }
            Action::Leave => self.selected = t.move_layers(range, t.folder_range(i).end, None),
            Action::Ungroup => t.group(range, None),
            Action::Rename => {
                if item.folder {
                    let name = group.unwrap().name;
                    self.rack.rename = Some((name.clone(), name));
                } else {
                    self.selected = i;
                    self.canvas.rename = true;
                }
            }
            Action::Toggle => {
                if item.folder {
                    let mut folder = group.unwrap();
                    folder.visible = !folder.visible;
                    t.group(range, Some(folder));
                } else {
                    let visible = t.layers[i].editor_visible_mut();
                    *visible = !*visible;
                }
            }
            Action::Change(kind) => {
                self.selected = i;
                t.layers[i].change(kind);
            }
            Action::Duplicate if range.len() + t.layers.len() <= 32 => {
                let mut layers = t.layers[range].to_vec();
                if item.folder {
                    let mut folder = group.unwrap();
                    folder.name = t.free_name(&folder.name);
                    for l in &mut layers {
                        l.folder = Some(folder.clone());
                    }
                }
                t.layers.splice(i..i, layers);
                self.selected = i;
            }
            Action::Delete if range.len() < t.layers.len() => {
                t.layers.drain(range);
                self.selected = i.min(t.layers.len() - 1);
            }
            _ => {}
        }
    }
    fn rename_group(&mut self, ui: &mut Ui) {
        let Some((name, mut value)) = self.rack.rename.take() else {
            return;
        };
        let Some(ix) = self
            .draft
            .layers
            .iter()
            .position(|l| l.folder.as_ref().is_some_and(|f| f.name == name))
        else {
            return;
        };
        ui.add(
            TextEdit::singleline(&mut value)
                .char_limit(48)
                .desired_width(ui.available_width()),
        );
        let v = value.trim();
        let unique =
            !v.is_empty() && (name.eq_ignore_ascii_case(v) || self.draft.free_name(v) == v);
        ui.horizontal(|ui| {
            if ui.add_enabled(unique, Button::new(tr("Rename"))).clicked() {
                let mut f = self.draft.layers[ix].folder.clone().unwrap();
                if self.rack.closed.remove(&name) {
                    self.rack.closed.insert(v.to_owned());
                }
                f.name = v.to_owned();
                self.draft.group(self.draft.folder_range(ix), Some(f));
            } else if !ui.button(tr("Cancel")).clicked() {
                self.rack.rename = Some((name, value.clone()));
            }
        });
        if !unique {
            ui.weak(tr("Choose a unique folder name."));
        }
    }
    /// Share this side between the layers and the effects. Drag the line
    /// between them, or double-click it to start over.
    fn divide(&mut self, ui: &Ui, all: Rect) -> (Rect, Rect) {
        const GRIP: f32 = 13.;
        // The title, the buttons and at least one layer always fit above.
        let rename = if self.rack.rename.is_some() { 85. } else { 0. };
        let above = (80. + self.rack.buttons + rename).max(110.);
        let most = (all.height() - GRIP - above).max(64.);
        // Leave the heading and two rows accessible when the panel is tall enough.
        let least = (HEADING_INSET + 32. + 2. * (31. + ui.spacing().item_spacing.y)).min(most);
        let fit = |height: f32| height.clamp(least, most);
        let place = |height: f32| {
            let line = all.bottom() - height;
            Rect::from_x_y_ranges(all.x_range(), line - GRIP..=line)
        };
        let rows = TILES.len().div_ceil(2) as f32;
        let every = HEADING_INSET + rows * (31. + ui.spacing().item_spacing.y) + 64.;
        let mut grip = place(fit(self.rack.effects.map_or(every, f32::from)));
        let hit = ui
            .interact(grip, ui.id().with("effects-grip"), Sense::click_and_drag())
            .on_hover_and_drag_cursor(CursorIcon::ResizeVertical);
        if hit.double_clicked() {
            self.rack.effects = None;
        } else if primary_pointer(&hit)
            && hit.dragged()
            && let Some(at) = hit.interact_pointer_pos()
        {
            let height = fit(all.bottom() - at.y - GRIP / 2.);
            self.rack.effects = Some(height as u16);
            grip = place(height);
        }
        let ink = if hit.hovered() || hit.dragged() {
            GREEN
        } else {
            Color32::from_gray(72)
        };
        let p = ui.painter();
        p.hline(all.x_range(), grip.center().y, Stroke::new(1., ink));
        let knob = Rect::from_center_size(grip.center(), vec2(34., 4.));
        p.rect_filled(knob, 2, ink);
        (all.with_max_y(grip.top()), all.with_min_y(grip.bottom()))
    }
    pub(super) fn layer_panel(&mut self, ui: &mut Ui, height: f32) {
        let all = ui.available_rect_before_wrap();
        let all = Rect::from_min_size(all.min, vec2(all.width(), (height - 20.).max(1.)));
        let (upper, lower) = self.divide(ui, all);
        self.layers(&mut child(ui, upper, "studio-layers"));
        ScrollArea::vertical()
            .id_salt("effects")
            .auto_shrink([false, false])
            .show(&mut child(ui, lower, "studio-effects"), |ui| {
                self.effects(ui);
            });
        ui.advance_cursor_after_rect(all);
    }
    fn layers(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (title, _) =
                ui.allocate_exact_size(vec2(ui.available_width().max(1.), 32.), Sense::hover());
            fit_label(ui, title, Align::LEFT, tr("EFFECT LAYERS"), 14., GREEN);
        });
        self.rename_group(ui);
        let mut action = None;
        // Only the rows scroll. The buttons follow them and stay in view.
        let below = self.rack.buttons + ui.spacing().item_spacing.y;
        let room = ui.max_rect().bottom() - ui.cursor().top() - below;
        let rows = ScrollArea::vertical()
            .id_salt("layers")
            .auto_shrink([false, true])
            .min_scrolled_height(0.)
            .max_height(room.max(24.));
        rows.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.;
            let mut prior = None;
            for (i, l) in self.draft.layers.iter().enumerate() {
                let new = l.folder.is_some() && l.folder.as_ref() != prior;
                prior = l.folder.as_ref();
                for folder in [true, false] {
                    if (folder && !new)
                        || (!folder && prior.is_some_and(|f| self.rack.closed.contains(&f.name)))
                    {
                        continue;
                    }
                    let item = Entry { index: i, folder };
                    let (select, what) = ui
                        .push_id((i, folder), |ui| {
                            row(ui, item, &self.draft, self.selected, &mut self.rack)
                        })
                        .inner;
                    if select {
                        self.selected = i;
                    }
                    if let Some(a) = what {
                        action = Some((item, a));
                    }
                }
            }
        });
        if let Some((item, a)) = action {
            self.act(item, a);
        }
        let buttons = ui.horizontal_wrapped(|ui| {
            let n = self.draft.layers.len();
            let active = Entry {
                index: self.selected,
                folder: false,
            };
            let can_group = self.draft.layers[self.selected].folder.is_none();
            if ui
                .add_enabled(can_group, Button::new(tr("Add Group")))
                .on_hover_text(tr("Group the selected layer"))
                .clicked()
            {
                let name = self.draft.free_name(tr("Folder"));
                self.draft.layers[self.selected].folder = Some(Folder {
                    name: name.clone(),
                    visible: true,
                });
                self.rack.rename = Some((name.clone(), name));
            }
            if ui.add_enabled(n < 32, Button::new(tr("Copy"))).clicked() {
                self.act(active, Action::Duplicate);
            }
            if ui.add_enabled(n > 1, Button::new(tr("Trash"))).clicked() {
                self.act(active, Action::Delete);
            }
        });
        let height = buttons.response.rect.height();
        if self.rack.buttons != height {
            self.rack.buttons = height;
            ui.ctx().request_repaint();
        }
    }
    fn effects(&mut self, ui: &mut Ui) {
        panel_heading(ui, tr("ADD EFFECT"));
        ui.horizontal_wrapped(|ui| {
            for kind in TILES {
                if kind.is_none_or(|kind| choices().any(|k| k == kind)) {
                    self.effect_tile(ui, kind);
                }
            }
        });
        CollapsingHeader::new(tr("More effects"))
            .default_open(false)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for kind in MORE {
                        self.effect_tile(ui, Some(kind));
                    }
                });
            });
    }
    fn effect_tile(&mut self, ui: &mut Ui, kind: Option<Kind>) {
        // Ambient opens a separate editor and does not consume a layer.
        let enabled = kind.is_none() || self.draft.layers.len() < 32;
        let label = kind.map_or(tr("Ambient Awareness"), effect_label);
        let text_start = 22.;
        let width = ((ui.max_rect().width() - ui.spacing().item_spacing.x) * 0.5)
            .floor()
            .max(36.);
        let galley = ui.painter().layout(
            label.into(),
            FontId::proportional(12.),
            if enabled { INK } else { SOFT },
            (width - text_start - 2.).max(1.),
        );
        let size = vec2(width, (galley.size().y + 3.).max(31.));
        let (r, response) = ui.allocate_exact_size(
            size,
            if enabled && kind.is_some() {
                Sense::click_and_drag()
            } else if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        // Another button or an interrupted press never carries an effect away.
        let held = kind.filter(|_| enabled && primary_pointer(&response));
        if let Some(kind) = held {
            response.dnd_set_drag_payload(kind);
        }
        if response.hovered() {
            ui.painter().rect_filled(r, 2, Color32::from_gray(46));
        }
        let center = r.left_center() + vec2(10., 0.);
        if let Some(kind) = kind {
            badge(ui.painter(), center, kind);
            if response.dragged()
                && eframe::egui::DragAndDrop::has_payload_of_type::<Kind>(ui.ctx())
            {
                ghost(ui, kind, label);
            }
        } else {
            let stroke = Stroke::new(1.4, GREEN);
            ui.painter().rect_stroke(
                Rect::from_center_size(center - vec2(0., 2.), vec2(14., 10.)),
                1,
                stroke,
                StrokeKind::Inside,
            );
            ui.painter()
                .line_segment([center + vec2(-4., 6.), center + vec2(4., 6.)], stroke);
        }
        ui.painter().galley(
            r.left_center() + vec2(text_start, -galley.size().y * 0.5),
            galley,
            INK,
        );
        if !enabled {
            return;
        }
        if response
            .on_hover_text(if kind.is_none() {
                tr("Blend Ambient over this timeline").to_owned()
            } else {
                trf!("Add {0}. Or drag it to a layer or device", label)
            })
            .clicked()
        {
            let Some(kind) = kind else {
                self.rack.open_ambient = true;
                return;
            };
            let folder = self.draft.layers[self.selected].folder.clone();
            self.place(kind, self.selected, folder, &self.coverage(kind));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row_rects(frame: &FullOutput, label: &str) -> Vec<Rect> {
        frame
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .collect()
    }
    #[test]
    fn layer_list_drops_only_follow_a_continuous_primary_drag() {
        use crate::ui::test_input;
        for button in [PointerButton::Primary, PointerButton::Secondary] {
            let ctx = Context::default();
            let mut e = Editor::default();
            e.draft.layers[0].name = "First".into();
            let mut copy = e.draft.layers[0].clone();
            copy.name = "Second".into();
            e.draft.layers.push(copy);
            let mut draw =
                |events| test_input::frame(&ctx, 420., events, |ui| e.layer_panel(ui, 600.));
            let frame = draw(vec![]);
            let from = test_input::label(&frame, "First");
            let to = test_input::label(&frame, "Second") + vec2(0., 8.);
            for event in test_input::drag(from, to, button) {
                draw(vec![event]);
            }
            assert_eq!(
                e.draft.layers[0].name == "Second",
                button == PointerButton::Primary
            );
        }
    }

    #[test]
    fn group_operations_keep_selected_layer_and_valid_timing() {
        let mut e = Editor::default();
        let group = Entry {
            index: 0,
            folder: true,
        };
        let layer = Entry::default();
        e.draft.layers[0].folder = Some(Folder {
            name: "Group".into(),
            visible: true,
        });
        e.act(layer, Action::Duplicate);
        e.act(group, Action::Duplicate);
        assert_eq!(e.draft.folder_range(0), 0..2);
        e.act(group, Action::Toggle);
        assert!(!e.draft.layers[1].enabled());
        assert!(e.draft.layers[2].enabled());
        e.act(group, Action::Delete);
        e.act(layer, Action::Leave);
        assert_eq!(e.selected, 1);
        assert_eq!(e.draft.layers[1].folder, None);
        e.act(group, Action::Ungroup);
        assert_eq!(e.draft.layers[0].folder, None);
        // The per-row options menu drives the same actions through act().
        e.act(layer, Action::Change(Kind::Static));
        assert_eq!(e.draft.layers[0].kind, Kind::Static);
        assert_eq!(e.draft.layers[0].name, "Static");
        e.act(layer, Action::Rename);
        assert!(e.canvas.rename);
        e.draft.validate().unwrap();
    }
    const GUIDE_TILES: [&str; 11] = [
        "Ambient Awareness",
        "Audio Meter",
        "Breathing",
        "Fire",
        "Reactive",
        "Ripple",
        "Spectrum Cycling",
        "Starlight",
        "Static",
        "Wave",
        "Wheel",
    ];
    const EXTRA_TILES: [&str; 3] = ["Gradient", "Tidal", "Battery Level"];
    fn all_texts(frame: &FullOutput) -> Vec<String> {
        frame
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }
    /// Tile labels drawn between the ADD EFFECT heading and the More effects
    /// disclosure, in render order.
    fn visible_tiles(frame: &FullOutput, names: &[&str]) -> Vec<String> {
        let texts = all_texts(frame);
        let start = texts
            .iter()
            .position(|t| t == "ADD EFFECT")
            .expect("ADD EFFECT heading");
        let end = texts[start..]
            .iter()
            .position(|t| t == "More effects")
            .map_or(texts.len(), |n| start + n);
        texts[start..end]
            .iter()
            .filter(|t| names.contains(&t.as_str()))
            .cloned()
            .collect()
    }
    #[test]
    fn localized_effect_tiles_fit_the_narrow_studio_panel() {
        let saved = Language::current();
        let expected = GUIDE_TILES.len() - usize::from(!crate::meter::AVAILABLE);
        for &language in Language::ALL {
            language.activate();
            let ctx = Context::default();
            crate::ui::style::configure(&ctx);
            let mut e = Editor::default();
            for width in [250., 263., 302.] {
                let frame = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640., 900.))),
                        ..Default::default()
                    },
                    |ui| {
                        ui.horizontal_top(|ui| {
                            panel(ui, "layers-panel", width, 800., true, |ui| {
                                e.layer_panel(ui, 800.);
                            });
                        });
                    },
                );
                let mut found = 0;
                let title = frame.shapes.iter().find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == tr("ADD EFFECT") => {
                        Some((t.visual_bounding_rect(), s.clip_rect))
                    }
                    _ => None,
                });
                let (bounds, clip) = title.expect("Effects heading");
                assert!(
                    clip.expand(0.5).contains_rect(bounds),
                    "{language:?} at {width}: {bounds:?} outside {clip:?}"
                );
                for s in &frame.shapes {
                    if let Shape::Text(t) = &s.shape
                        && GUIDE_TILES.iter().any(|k| t.galley.text() == tr(k))
                    {
                        found += 1;
                        let bounds = t.visual_bounding_rect();
                        assert!(
                            bounds.right() <= s.clip_rect.right() + 0.5,
                            "{language:?} at {width}: {} {bounds:?} outside {:?}",
                            t.galley.text(),
                            s.clip_rect
                        );
                    }
                }
                assert_eq!(found, expected, "{language:?} at {width}");
            }
        }
        saved.activate();
    }
    #[test]
    fn add_effect_tiles_follow_the_guide_order_and_hide_the_extras() {
        let ctx = Context::default();
        let mut e = Editor::default();
        let width = 320.;
        let draw = |e: &mut Editor, events: Vec<Event>| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 900.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(width);
                    e.layer_panel(ui, 900.);
                },
            )
        };
        let pointer = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let frame = draw(&mut e, vec![]);
        let expected: Vec<&str> = GUIDE_TILES
            .into_iter()
            .filter(|name| *name != "Audio Meter" || crate::meter::AVAILABLE)
            .collect();
        assert_eq!(visible_tiles(&frame, &GUIDE_TILES), expected);
        // Gradient, Tidal and Battery Level stay out of the grid until asked.
        assert!(visible_tiles(&frame, &EXTRA_TILES).is_empty());
        assert_eq!(row_rects(&frame, "More effects").len(), 1);
        // Opening More effects reveals the three extra tiles.
        let at = row_rects(&frame, "More effects")[0].center();
        draw(&mut e, vec![Event::PointerMoved(at), pointer(at, true)]);
        draw(&mut e, vec![pointer(at, false)]);
        let open = draw(&mut e, vec![]);
        let texts = all_texts(&open);
        let more = texts
            .iter()
            .position(|t| t == "More effects")
            .expect("More effects");
        let extras: Vec<String> = texts[more..]
            .iter()
            .filter(|t| EXTRA_TILES.contains(&t.as_str()))
            .cloned()
            .collect();
        assert_eq!(extras, EXTRA_TILES);
        // The 32-layer ceiling still disables every tile.
        e.draft.layers = (0..32)
            .map(|_| Layer::new(Kind::Static, e.draft.length))
            .collect();
        let full = draw(&mut e, vec![]);
        let at = row_rects(&full, "Wheel")[0].center();
        draw(&mut e, vec![Event::PointerMoved(at), pointer(at, true)]);
        draw(&mut e, vec![pointer(at, false)]);
        assert_eq!(e.draft.layers.len(), 32);
    }
    #[test]
    fn an_effect_dropped_on_the_list_covers_the_same_as_a_click() {
        use crate::ui::test_input;
        let ctx = Context::default();
        let mut e = Editor::default();
        let target = Output::Product(619);
        let layer = &mut e.draft.layers[0];
        layer.name = "First".into();
        layer.target = Some(target);
        layer.pixels = Some(crate::studio::layout::Selection {
            layout: 1,
            cells: [0x0102].into(),
        });
        let covered = layer.clone();
        let draw = |e: &mut Editor, events| {
            test_input::frame(&ctx, 420., events, |ui| e.layer_panel(ui, 600.))
        };
        draw(&mut e, vec![]);
        let frame = draw(&mut e, vec![]);
        let from = test_input::label(&frame, "Wave");
        let to = test_input::label(&frame, "First") + vec2(0., 8.);
        for event in test_input::drag(from, to, PointerButton::Primary) {
            draw(&mut e, vec![event]);
        }
        assert_eq!(e.draft.layers.len(), 2);
        assert_eq!(e.draft.layers[1].kind, Kind::Wave);
        for l in &e.draft.layers {
            assert_eq!(l.target, covered.target);
            assert_eq!(l.pixels, covered.pixels);
        }
    }
    #[test]
    fn the_title_and_buttons_stay_in_view_while_the_layers_scroll() {
        use crate::i18n::Language;
        let saved = Language::current();
        for &language in Language::ALL {
            language.activate();
            for (width, height) in [(230., 344.), (430., 720.)] {
                let ctx = Context::default();
                crate::ui::configure_fonts(&ctx);
                let mut e = Editor::default();
                e.draft.layers = (0..32)
                    .map(|i| {
                        let mut l = Layer::new(Kind::Static, e.draft.length);
                        l.name = format!("L{i}");
                        l
                    })
                    .collect();
                let mut now = 0.;
                let mut draw = |e: &mut Editor, events: Vec<Event>| {
                    now += 0.1;
                    crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            time: Some(now),
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
                            events,
                            ..Default::default()
                        },
                        |ui| e.layer_panel(ui, height),
                    )
                };
                // Shapes outside their clip rectangle are not on screen.
                let shown = |f: &FullOutput, name: &str| {
                    f.shapes.iter().find_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.text() == name => {
                            let r = t.visual_bounding_rect();
                            s.clip_rect.expand(0.5).contains_rect(r).then_some(r)
                        }
                        _ => None,
                    })
                };
                let fixed = |f: &FullOutput| {
                    ["EFFECT LAYERS", "Add Group", "Copy", "Trash"].map(|name| {
                        shown(f, tr(name))
                            .unwrap_or_else(|| panic!("{language:?} {width}: {name} is hidden"))
                    })
                };
                draw(&mut e, vec![]);
                draw(&mut e, vec![]);
                let first = draw(&mut e, vec![]);
                let at = shown(&first, "L0").expect("the first layer").center();
                assert!(shown(&first, "L31").is_none());
                let before = fixed(&first);
                for _ in 0..30 {
                    draw(
                        &mut e,
                        vec![
                            Event::PointerMoved(at),
                            Event::MouseWheel {
                                unit: eframe::egui::MouseWheelUnit::Point,
                                delta: vec2(0., -120.),
                                phase: eframe::egui::TouchPhase::Move,
                                modifiers: Modifiers::NONE,
                            },
                        ],
                    );
                }
                let last = draw(&mut e, vec![]);
                assert!(shown(&last, "L0").is_none() && shown(&last, "L31").is_some());
                assert_eq!(fixed(&last), before, "{language:?} {width}");
            }
        }
        saved.activate();
    }
    #[test]
    fn dragging_the_line_resizes_the_effects_list() {
        let ctx = Context::default();
        let mut e = Editor::default();
        let draw = |e: &mut Editor, events: Vec<Event>| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(300., 700.))),
                    events,
                    ..Default::default()
                },
                |ui| e.layer_panel(ui, 700.),
            )
        };
        let pointer = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let title = |f: &FullOutput| row_rects(f, "ADD EFFECT")[0].top();
        let frame = draw(&mut e, vec![]);
        let before = title(&frame);
        let draft = e.draft.clone();
        // The line is there before the pointer finds it.
        let line = frame
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::LineSegment { points, .. } if points[0].y == points[1].y => Some(points[0]),
                _ => None,
            })
            .find(|p| p.y < before && p.y > before - 24.)
            .expect("A line above the effects")
            + vec2(60., 0.);
        let up = line - vec2(0., 100.);
        draw(&mut e, vec![Event::PointerMoved(line), pointer(line, true)]);
        draw(&mut e, vec![Event::PointerMoved(up)]);
        draw(&mut e, vec![pointer(up, false)]);
        let after = title(&draw(&mut e, vec![]));
        assert!((before - after - 100.).abs() < 9., "{before} {after}");
        assert!(e.rack.effects.is_some());
        assert_eq!(e.draft, draft);
        // Opening other lighting keeps it.
        let height = e.rack.effects;
        e.load("Other", Timeline::default());
        assert_eq!(e.rack.effects, height);
    }
    #[test]
    fn each_layer_row_has_a_misc_button_right_of_the_name_inside_the_panel() {
        let ctx = Context::default();
        let mut e = Editor::default();
        e.draft.layers.push(Layer::new(Kind::Wave, e.draft.length));
        e.draft
            .layers
            .push(Layer::new(Kind::Static, e.draft.length));
        let width = 300.;
        let draw = |e: &mut Editor, events: Vec<Event>| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 620.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(width);
                    e.layer_panel(ui, 620.);
                },
            )
        };
        let frame = draw(&mut e, vec![]);
        let buttons = row_rects(&frame, "•••");
        assert_eq!(buttons.len(), 3);
        for (i, name) in ["Gradient", "Wave", "Static"].into_iter().enumerate() {
            let text = row_rects(&frame, name);
            assert!(
                text.iter().any(|r| {
                    (r.center().y - buttons[i].center().y).abs() < 4.
                        && r.right() <= buttons[i].left()
                }),
                "{name} sits left of its row button: {text:?} {buttons:?}"
            );
            assert!(buttons[i].right() <= width - 1., "{name}: {buttons:?}");
        }
        // The row button opens the same options menu as a right click.
        e.draft.layers.push(Layer::new(Kind::Fire, e.draft.length));
        let frame = draw(&mut e, vec![]);
        let at = row_rects(&frame, "•••")[0].center();
        let pointer = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        draw(&mut e, vec![Event::PointerMoved(at), pointer(at, true)]);
        draw(&mut e, vec![pointer(at, false)]);
        let menu = draw(&mut e, vec![]);
        for item in ["Rename", "Change effect", "Duplicate", "Delete"] {
            assert!(!row_rects(&menu, item).is_empty(), "{item}");
        }
        let at = row_rects(&menu, "Duplicate")[0].center();
        draw(&mut e, vec![Event::PointerMoved(at), pointer(at, true)]);
        draw(&mut e, vec![pointer(at, false)]);
        assert_eq!(e.draft.layers.len(), 5);
        e.draft.validate().unwrap();
    }
}

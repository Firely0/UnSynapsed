//! Adjust screen-space locations without retargeting a layer, reading a
//! peripheral, or starting capture. Only a deliberate edit enters the draft.
use super::*;
use crate::studio::ambient::{Placement, default_extent};
use crate::studio::{Instance, Orientation};
use crate::ui::style::input_line;

/// Multiple drawings of one model have separate visual positions. Playback,
/// zone ownership and Ambient capture keep the single verified output.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(super) struct Drawing {
    pub target: Output,
    number: u16,
}

impl Drawing {
    pub(super) fn primary(target: Output) -> Self {
        Self { target, number: 1 }
    }
    pub(super) fn of(l: &Layer) -> Option<Self> {
        Some(Self {
            target: l.target?,
            number: l.instance.map_or(1, |d| d.number),
        })
    }
    pub(super) fn all(t: &Timeline, origins: &BTreeMap<Output, [i16; 2]>) -> BTreeSet<Self> {
        origins
            .keys()
            .copied()
            .map(Self::primary)
            .chain(t.layers.iter().filter_map(Self::of))
            .collect()
    }
    pub(super) fn name(self) -> String {
        let name = output_name(self.target);
        if self.number == 1 {
            name.to_owned()
        } else {
            format!("{name} #{}", self.number)
        }
    }
    pub(super) fn extra(self, t: &Timeline) -> Option<Instance> {
        (self.number != 1)
            .then(|| {
                t.layers
                    .iter()
                    .find(|l| Self::of(l) == Some(self))?
                    .instance
            })
            .flatten()
    }
    fn edit(self, t: &mut Timeline, mut change: impl FnMut(&mut Instance)) {
        for layer in &mut t.layers {
            if Self::of(layer) == Some(self)
                && let Some(extra) = &mut layer.instance
            {
                change(extra);
            }
        }
    }
    pub(super) fn center(self, t: &Timeline, origins: &BTreeMap<Output, [i16; 2]>) -> [i16; 2] {
        self.extra(t)
            .and_then(|i| i.placement)
            .map_or(origins[&self.target], |p| p.center)
    }
    fn extent(self, t: &Timeline) -> Option<[u16; 2]> {
        if let Some(extra) = self.extra(t) {
            extra.placement.map(|p| p.extent)
        } else {
            t.extents.get(&self.target).copied()
        }
    }
    /// It has a saved position, not one by default.
    pub(super) fn placed(self, t: &Timeline) -> bool {
        if self.number == 1 {
            t.positions.contains_key(&self.target)
        } else {
            self.extra(t).is_some_and(|i| i.placement.is_some())
        }
    }
    pub(super) fn orientation(self, t: &Timeline) -> Orientation {
        self.extra(t)
            .map_or_else(|| t.orientation(self.target), |i| i.orientation)
    }
    fn rotate(self, t: &mut Timeline, turn: Orientation) {
        if self.number == 1 {
            t.rotate(self.target, turn);
        } else {
            self.edit(t, |i| {
                i.orientation = i.orientation.then(turn);
                if let Some(p) = &mut i.placement {
                    p.extent = turn.size(p.extent);
                    *p = p.constrained();
                }
            });
        }
    }
    fn store(
        self,
        t: &mut Timeline,
        origins: &BTreeMap<Output, [i16; 2]>,
        p: Placement,
        sized: bool,
    ) {
        if self.number == 1 {
            record(t, origins, self.target, p, sized);
        } else {
            self.edit(t, |i| i.placement = Some(p.constrained()));
        }
    }
}

fn bounds(board: Rect, place: Placement) -> Rect {
    let scale = board.size() / 2000.;
    let [x, y] = place.center.map(f32::from);
    let [w, h] = place.extent.map(f32::from);
    let top = board.center() + vec2(x - (w / 2.).floor(), y - (h / 2.).floor()) * scale;
    Rect::from_min_size(top, vec2(w, h) * scale)
}

// Show the complete footprint of older saved scenes even if their
// unconstrained centers put part of the default area outside the board.
fn board(available: Rect, items: impl Iterator<Item = Placement>) -> Rect {
    let mut span = [1000; 2];
    for item in items {
        for (k, n) in span.iter_mut().enumerate() {
            let low = i32::from(item.center[k]) - i32::from(item.extent[k]) / 2;
            *n = (*n).max(-low).max(low + i32::from(item.extent[k]));
        }
    }
    let zoom = 1000. / span[0].max(span[1]) as f32;
    Rect::from_center_size(available.center(), available.size() * zoom)
}

/// The area to hold a device by, however small it is.
fn reach(rect: Rect) -> Rect {
    Rect::from_center_size(rect.center(), rect.size().max(Vec2::splat(22.)))
}
fn handles(rect: Rect, canvas: Rect) -> (Rect, Rect) {
    let body = reach(rect);
    let mut anchor = rect.right_bottom();
    if rect.width() < 24. && rect.height() < 24. {
        anchor = rect.center() + Vec2::splat(15.);
    }
    let grip = Rect::from_center_size(canvas.shrink(11.).clamp(anchor), Vec2::splat(22.));
    (body, grip)
}

// Give narrow devices the same room for a name as a keyboard. Keep all
// labels inside the canvas and off the lighting map and resize handles.
pub(super) fn label_rect(canvas: Rect, device: Rect, size: Vec2, taken: &[Rect]) -> Option<Rect> {
    let room = canvas.shrink(3.);
    let size = size + Vec2::splat(2.);
    if size.x > room.width() || size.y > room.height() {
        return None;
    }
    let center = device.center();
    let x = (center.x - size.x / 2.).clamp(room.left(), (room.right() - size.x).max(room.left()));
    let y = (center.y - size.y / 2.).clamp(room.top(), (room.bottom() - size.y).max(room.top()));
    [
        pos2(x, device.bottom() + 4.),
        pos2(x, device.top() - size.y - 4.),
        pos2(device.right() + 4., y),
        pos2(device.left() - size.x - 4., y),
    ]
    .into_iter()
    .map(|min| Rect::from_min_size(min, size))
    .find(|rect| {
        canvas.contains_rect(*rect) && !taken.iter().any(|other| other.intersects(rect.expand(1.)))
    })
}

fn moved(start: Placement, delta: Vec2, grip: bool) -> Placement {
    let mut place = start;
    for k in 0..2 {
        if grip {
            // Keep the opposite corner fixed while resizing. Use whole
            // canvas units, independent of display scale and drag cadence.
            let lo =
                (i32::from(start.center[k]) - i32::from(start.extent[k]) / 2).clamp(-1000, 999);
            let hi =
                (lo + i32::from(start.extent[k]) + delta[k].round().clamp(-4000., 4000.) as i32)
                    .clamp(lo + 1, 1000);
            place.extent[k] = (hi - lo) as u16;
            place.center[k] = (lo + (hi - lo) / 2) as i16;
        } else {
            place.center[k] = (f32::from(start.center[k]) + delta[k])
                .round()
                .clamp(-1000., 1000.) as i16;
        }
    }
    place
}

fn record(
    t: &mut Timeline,
    origins: &BTreeMap<Output, [i16; 2]>,
    id: Output,
    place: Placement,
    sized: bool,
) {
    if t.positions.is_empty() && origins.len() <= 512 {
        // Freeze the untouched centers as well, so adding another product
        // never moves a neighbor after the first edit.
        t.positions.clone_from(origins);
    }
    if t.positions.len() >= 512 && !t.positions.contains_key(&id) {
        return;
    }
    // Legacy positions control waves and ripples over the entire board.
    // Only a user-sized rectangle must fit inside it. A single device can
    // have a 2000-unit default width and must still be movable on X.
    let place = if sized { place.constrained() } else { place };
    t.positions.insert(id, place.center);
    if sized {
        t.extents.insert(id, place.extent);
    }
}

/// How close, in points on screen, a moving device snaps to a neighbor.
const SNAP: f32 = 8.;
/// Canvas units for one press of an arrow key, and with Shift.
const STEPS: [f32; 2] = [5., 50.];
const ARROWS: [(Key, Vec2); 4] = [
    (Key::ArrowLeft, vec2(-1., 0.)),
    (Key::ArrowRight, vec2(1., 0.)),
    (Key::ArrowUp, vec2(0., -1.)),
    (Key::ArrowDown, vec2(0., 1.)),
];

/// A device being moved or resized, from the press to the release.
pub(super) struct Carry {
    handle: Id,
    before: Timeline,
    start: Placement,
    press: Pos2,
    /// The pointer has moved far enough. Just holding a device starts a drag
    /// too, and that must not move it.
    moving: bool,
    board: Vec2,
    /// What lies on it, and where that was.
    riders: Vec<(Drawing, Placement)>,
}

/// A device being moved by a held arrow key or a number field. What lay on it
/// at the start stays on it, and nothing it passes is picked up.
pub(super) struct Push {
    id: Drawing,
    riders: Vec<Drawing>,
}

/// A line where two devices meet: its place on one axis and its ends.
type Guides = [Option<(f32, Rangef)>; 2];

fn footprint(place: Placement) -> Rect {
    bounds(
        Rect::from_center_size(Pos2::ZERO, Vec2::splat(2000.)),
        place,
    )
}

/// Line a moving device up with the edges and centers of the others.
fn snap(place: Placement, sized: bool, others: &[Rect], within: Vec2) -> (Placement, Guides) {
    let moving = footprint(place);
    let mut shift = Vec2::ZERO;
    let mut guides: Guides = [None; 2];
    for axis in 0..2 {
        let sides = |r: Rect| [r.min[axis], r.center()[axis], r.max[axis]];
        let across = |r: Rect| Rangef::new(r.min[1 - axis], r.max[1 - axis]);
        let [low, middle, high] = sides(moving);
        let own = across(moving);
        let mut best = f32::INFINITY;
        for &other in others {
            let [l, m, h] = sides(other);
            let span = across(other);
            let mut pairs = vec![(low, l), (high, h), (middle, m)];
            // Only neighbors can touch.
            if own.intersection(span).span() >= 0. {
                pairs.extend([(low, h), (high, l)]);
            }
            for (from, to) in pairs {
                let by = to - from;
                if by.abs() <= within[axis] && by.abs() < best {
                    best = by.abs();
                    shift[axis] = by;
                    let ends = Rangef::new(own.min.min(span.min), own.max.max(span.max));
                    guides[axis] = Some((to, ends));
                }
            }
        }
    }
    let mut to = moved(place, shift, false);
    if sized {
        to = to.constrained();
    }
    // The edge of the canvas can be in the way.
    for axis in 0..2 {
        let by = f32::from(to.center[axis]) - f32::from(place.center[axis]);
        if (by - shift[axis]).abs() > 0.5 {
            guides[axis] = None;
        }
    }
    (to, guides)
}

fn family(target: Output) -> &'static str {
    match target {
        Output::Mouse => "Mouse",
        Output::Dock => "",
        Output::Product(model) => crate::catalog::PRODUCTS
            .get(&model)
            .map_or("", |p| p.family),
    }
}

/// The mice that lie on this device, if it is a mat. They move with it.
fn riders(mat: Drawing, all: &[(Drawing, Placement)]) -> Vec<(Drawing, Placement)> {
    let Some((_, place)) = all.iter().find(|(id, _)| *id == mat) else {
        return Vec::new();
    };
    if family(mat.target) != "Mouse mat" {
        return Vec::new();
    }
    let area = footprint(*place);
    all.iter()
        .filter(|(id, p)| {
            let [x, y] = p.center.map(f32::from);
            family(id.target) == "Mouse" && area.contains(pos2(x, y))
        })
        .copied()
        .collect()
}

/// How far a device can move with everything on it. At the edge of the canvas
/// all of them stop together, so a mouse keeps its place on the mat.
fn together(by: [i32; 2], all: impl Iterator<Item = (Placement, bool)>) -> [i32; 2] {
    let (mut low, mut high) = ([-4000; 2], [4000; 2]);
    for (place, sized) in all {
        for k in 0..2 {
            let end = |far: i16| {
                let mut to = place;
                to.center[k] = far;
                let to = if sized { to.constrained() } else { to };
                i32::from(to.center[k]) - i32::from(place.center[k])
            };
            low[k] = low[k].max(end(-1000).min(0));
            high[k] = high[k].min(end(1000).max(0));
        }
    }
    [0, 1].map(|k| by[k].clamp(low[k], high[k]))
}

/// Move a device from where it started, and what lies on it. Returns whether
/// it got there on each axis.
fn carry_to(
    t: &mut Timeline,
    origins: &BTreeMap<Output, [i16; 2]>,
    (id, start): (Drawing, Placement),
    to: Placement,
    riders: &[(Drawing, Placement)],
) -> [bool; 2] {
    let wanted = [0, 1].map(|k| i32::from(to.center[k]) - i32::from(start.center[k]));
    let all = [(id, start)].into_iter().chain(riders.iter().copied());
    let all = all
        .map(|(id, place)| (id, place, id.extent(t).is_some()))
        .collect::<Vec<_>>();
    let by = together(wanted, all.iter().map(|&(_, place, sized)| (place, sized)));
    let delta = vec2(by[0] as f32, by[1] as f32);
    for (id, place, sized) in all {
        id.store(t, origins, moved(place, delta, false), sized);
    }
    [0, 1].map(|k| by[k] == wanted[k])
}

/// The drawing order, from the back to the front. The selected device is in
/// front of the others, and mice are in front of the mat they lie on.
fn stack(all: &[(Drawing, Placement)], focus: Drawing, board: Rect) -> Vec<Drawing> {
    let above = riders(focus, all);
    let (mut order, others): (Vec<_>, Vec<_>) = all
        .iter()
        .map(|(id, _)| *id)
        .filter(|&id| id != focus && !above.iter().any(|a| a.0 == id))
        .partition(|id| family(id.target) == "Mouse mat");
    order.extend(others);
    // A large mouse can hide nearly all of a small mat. Once it is selected,
    // the mat goes in front, or it could not be dragged.
    let covered = |area: Rect| {
        let over = above.iter().map(|(_, p)| reach(bounds(board, *p)));
        let hidden = over.map(|r| r.intersect(area)).filter(Rect::is_positive);
        hidden.map(|r| r.area()).sum::<f32>() > area.area() * 0.75
    };
    let hidden = all
        .iter()
        .find(|(id, _)| *id == focus)
        .is_some_and(|(_, p)| covered(reach(bounds(board, *p))));
    let above = above.iter().map(|(id, _)| *id);
    if hidden {
        order.extend(above);
        order.push(focus);
    } else {
        order.push(focus);
        order.extend(above);
    }
    order
}

fn field<T: eframe::egui::emath::Numeric>(
    ui: &mut Ui,
    name: &str,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
) -> Response {
    let width = (text_width(ui, name, 14.) + 6.).clamp(62., 164.);
    ui.allocate_ui_with_layout(
        vec2(width, 50.),
        eframe::egui::Layout::top_down(Align::Min),
        |ui| {
            ui.weak(name);
            ui.add_sized(vec2(width, 28.), numeric_drag(value, range, |field| field))
        },
    )
    .inner
}

impl Canvas {
    /// An arrow key that moves a device is still down. All its steps are
    /// one edit.
    pub(in super::super) fn nudging(&self, ui: &Ui) -> bool {
        self.nudged
            && self.tool == Tool::Move
            && ui.input(|i| ARROWS.iter().any(|(key, _)| i.key_down(*key)))
    }
    /// Esc during a drag puts the devices back, also if the button is let go
    /// at the same time.
    pub(super) fn put_back(&mut self, ui: &Ui, t: &mut Timeline) {
        if !ui.input(|i| i.pointer.primary_down() || i.pointer.primary_released()) {
            self.carry = None;
        }
        if self.carry.is_some()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
            && let Some(carry) = self.carry.take()
        {
            *t = carry.before;
        }
    }
    /// How far the arrow keys move the selected device now.
    fn nudge(&mut self, ui: &Ui) -> Vec2 {
        let mut by = Vec2::ZERO;
        if ui.is_enabled()
            && ui.ctx().memory(|m| m.focused().is_none())
            && !ui.input(|i| i.pointer.any_down())
        {
            let [step, large] = STEPS;
            for (key, way) in ARROWS {
                for (m, size) in [(Modifiers::SHIFT, large), (Modifiers::NONE, step)] {
                    let count = ui.input_mut(|i| i.count_and_consume_key(m, key));
                    by += way * size * count as f32;
                }
            }
        }
        self.nudged = by != Vec2::ZERO || self.nudging(ui);
        by
    }

    pub(super) fn arrange(&mut self, ui: &mut Ui, t: &mut Timeline, zones: &Zones, maps: &Maps) {
        let mut origins = self.origins(t, zones);
        let drawings = Drawing::all(t, &origins);
        let Some(&first) = drawings.first() else {
            return;
        };
        let mut focus = self
            .placement
            .or(self.current.map(Drawing::primary))
            .filter(|id| drawings.contains(id))
            .unwrap_or(first);
        ui.horizontal_wrapped(|ui| {
            ComboBox::from_id_salt("placement")
                .width(ui.available_width().min(225.))
                .truncate()
                .selected_text(focus.name())
                .show_ui(ui, |ui| {
                    for &id in &drawings {
                        ui.selectable_value(&mut focus, id, id.name());
                    }
                });
            if small(ui, tr("Reset positions")).clicked() {
                t.positions.clear();
                t.extents.clear();
                for i in t.layers.iter_mut().filter_map(|l| l.instance.as_mut()) {
                    i.placement = None;
                }
                origins = self.origins(t, zones);
            }
            let mut show = !self.no_names;
            if ui.checkbox(&mut show, tr("Device names")).changed() {
                self.no_names = !show;
            }
        });
        self.placement = Some(focus);
        if drawings.len() > origins.len() {
            ui.weak(tr("Instances of the same model share a lighting output."));
        }
        let count = origins.len();
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Rotate"));
            for (label, turn) in [
                (tr("Counterclockwise"), crate::studio::Orientation::Left),
                (tr("Clockwise"), crate::studio::Orientation::Right),
            ] {
                if small(ui, label).clicked() {
                    focus.rotate(t, turn);
                    origins = self.origins(t, zones);
                }
            }
            ui.weak(format!("{}°", focus.orientation(t).degrees()));
        });
        let nudge = self.nudge(ui);
        let mut carry = self.carry.take();
        let mut push = self.push.take();
        let extent = |drawing: Drawing, t: &Timeline| {
            default_extent(
                self.arrangement_map(drawing.target, maps, t)
                    .map_or([1, 1], |m| drawing.orientation(t).size(m.size)),
                count,
            )
        };
        let placement = |drawing: Drawing, t: &Timeline, origins: &BTreeMap<_, _>| Placement {
            center: drawing.center(t, origins),
            extent: drawing.extent(t).unwrap_or_else(|| extent(drawing, t)),
        };
        let places = |t: &Timeline, origins: &BTreeMap<_, _>| {
            let all = drawings.iter().map(|&id| (id, placement(id, t, origins)));
            all.collect::<Vec<_>>()
        };
        let mut current = placement(focus, t, &origins);
        let before = current;
        if nudge != Vec2::ZERO {
            current = moved(current, nudge, false);
        }
        ui.horizontal_wrapped(|ui| {
            let mut adjust = current != before;
            let mut size = false;
            let mut held = self.nudged;
            for (i, key) in ["X", "Y"].into_iter().enumerate() {
                let field = field(ui, key, &mut current.center[i], -1000..=1000);
                adjust |= field.changed();
                held |= field.dragged() || field.has_focus();
            }
            for (i, key) in ["Width", "Height"].into_iter().enumerate() {
                size |= field(ui, tr(key), &mut current.extent[i], 1..=2000).changed();
            }
            if size || adjust {
                let sized = size || focus.extent(t).is_some();
                if sized {
                    current = current.constrained();
                }
                if size {
                    focus.store(t, &origins, current, sized);
                } else {
                    let all = places(t, &origins);
                    push.take_if(|p| p.id != focus);
                    let push = push.get_or_insert_with(|| Push {
                        id: focus,
                        riders: riders(focus, &all).iter().map(|r| r.0).collect(),
                    });
                    let mut with = all;
                    with.retain(|(id, _)| push.riders.contains(id));
                    carry_to(t, &origins, (focus, before), current, &with);
                }
                for (target, center) in &mut origins {
                    if let Some(saved) = t.positions.get(target) {
                        *center = *saved;
                    }
                }
            }
            if !held {
                push = None;
            }
            if focus.extent(t).is_some() && small(ui, tr("Reset size")).clicked() {
                if focus.number == 1 {
                    t.extents.remove(&focus.target);
                } else {
                    current.extent = extent(focus, t);
                    focus.store(t, &origins, current, true);
                }
            }
        });
        ui.weak(tr("Drag devices to set the path of waves and ripples."));
        caption(
            ui,
            tr("Drag a device to move it. Drag its lower-right corner to resize its Ambient area."),
        );
        caption(
            ui,
            tr(
                "Devices snap to their neighbors. Hold Alt to place them freely. The arrow keys move the selected device.",
            ),
        );
        let width = ui.available_width().max(1.);
        let height = self.display_height(ui);
        let (canvas, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let painter = ui.painter_at(canvas);
        painter.rect_filled(canvas, 5, Color32::from_gray(11));
        let area = canvas.shrink2(vec2((width * 0.06).min(24.), 26.));
        let available = Rect::from_center_size(
            area.center(),
            vec2(area.width().min(area.height() * 1.65), area.height()),
        );
        let all = places(t, &origins);
        let board = board(available, all.iter().map(|(_, place)| *place));
        for i in 0..=10 {
            let frac = i as f32 / 10.;
            let x = board.left() + board.width() * frac;
            let y = board.top() + board.height() * frac;
            let line = Stroke::new(1., Color32::from_gray(if i == 5 { 44 } else { 24 }));
            painter.vline(x, board.y_range(), line);
            painter.hline(board.x_range(), y, line);
        }
        // Draw the selected device last. Overlapping or narrow strips can
        // always be selected with the menu, including at high DPI.
        let order = stack(&all, focus, board);
        let mut guides: Guides = [None; 2];
        let mut next = focus;
        let mut names = Vec::new();
        let mut taken = Vec::new();
        for id in order {
            let place = placement(id, t, &origins);
            let rect = bounds(board, place);
            // Very thin strips and older scenes with an edge at the canvas
            // border need a reachable hit area, independent of LED geometry.
            let (body, grip) = handles(rect, canvas);
            #[cfg(test)]
            ui.data_mut(|m| m.insert_temp(Id::new(("device-rect", id.target)), rect));
            let name = id.name();
            let handle = ui
                .interact(
                    body.intersect(canvas),
                    ui.id().with(("move-device", id)),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(CursorIcon::Grab)
                .on_hover_text(&name);
            let resize = ui
                .interact(
                    grip.intersect(canvas),
                    ui.id().with(("size-device", id)),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(CursorIcon::ResizeNwSe)
                .on_hover_text(tr("Resize"));
            for (response, resizing) in [(&handle, false), (&resize, true)] {
                let primary = primary_pointer(response);
                let dragging = primary && response.dragged();
                if response.clicked() || dragging {
                    next = id;
                }
                if primary
                    && response.drag_started()
                    && let Some(press) = ui.input(|i| i.pointer.press_origin())
                {
                    carry = Some(Carry {
                        handle: response.id,
                        before: t.clone(),
                        start: place,
                        press,
                        moving: false,
                        board: board.size(),
                        riders: if resizing {
                            Vec::new()
                        } else {
                            riders(id, &all)
                        },
                    });
                }
                if primary
                    && (response.dragged() || response.drag_stopped())
                    && let Some(carry) = carry.as_mut().filter(|c| c.handle == response.id)
                    && let Some(at) =
                        edit_position(response).or_else(|| ui.ctx().pointer_interact_pos())
                {
                    let slack = ui.ctx().options(|o| o.input_options.max_click_dist);
                    carry.moving |= carry.press.distance(at) > slack;
                    if !carry.moving {
                        continue;
                    }
                    let units = Vec2::splat(2000.) / carry.board;
                    let sized = id.extent(t).is_some();
                    let mut changed = moved(carry.start, (at - carry.press) * units, resizing);
                    if !resizing && !ui.input(|i| i.modifiers.alt) {
                        let others = all
                            .iter()
                            .filter(|(o, _)| *o != id && carry.riders.iter().all(|r| r.0 != *o))
                            .map(|(_, place)| footprint(*place))
                            .collect::<Vec<_>>();
                        (changed, guides) = snap(changed, sized, &others, units * SNAP);
                        if response.drag_stopped() {
                            guides = [None; 2];
                        }
                    }
                    if changed != place {
                        if resizing {
                            id.store(t, &origins, changed, true);
                        } else {
                            let from = (id, carry.start);
                            let there = carry_to(t, &origins, from, changed, &carry.riders);
                            for (guide, there) in guides.iter_mut().zip(there) {
                                guide.take_if(|_| !there);
                            }
                        }
                    }
                }
                if response.drag_stopped() {
                    carry.take_if(|c| c.handle == response.id);
                }
            }
            let on = id == focus || handle.hovered() || resize.hovered();
            let edge = if on { GREEN } else { SOFT };
            painter.rect_filled(rect, 3., Color32::from_gray(if on { 37 } else { 26 }));
            if let Some(layout) = self
                .arrangement_map(id.target, maps, t)
                .filter(|l| !l.size.contains(&0))
            {
                let turn = id.orientation(t);
                let [w, h] = turn.size(layout.size).map(f32::from);
                let scale = rect.size() / vec2(w, h);
                let clipped = painter.with_clip_rect(rect.intersect(canvas));
                for cell in layout.visible() {
                    let [x, y, w, h] = turn.cell(layout.size, cell.bounds).map(f32::from);
                    let size = (vec2(w, h) * scale - Vec2::splat(1.)).max(Vec2::splat(1.));
                    let tile = Rect::from_center_size(rect.min + vec2(x, y) * scale, size);
                    clipped.rect_filled(
                        tile,
                        1.,
                        GREEN.gamma_multiply(if on { 0.68 } else { 0.34 }),
                    );
                }
            }
            painter.rect_stroke(rect, 3., Stroke::new(1., edge), StrokeKind::Inside);
            if !self.no_names {
                names.push((rect, name));
                taken.extend([rect, grip.shrink(5.)]);
            }
            painter.rect_filled(grip.shrink(5.), 1., edge);
            painter.rect_stroke(grip.shrink(5.), 1., Stroke::new(1., BG), StrokeKind::Inside);
        }
        // A selected mat can cover its mice. Draw these outlines last so
        // the devices travelling with it stay visible throughout a move.
        for (id, place) in &all {
            let carried = carry
                .as_ref()
                .is_some_and(|c| c.moving && c.riders.iter().any(|(mouse, _)| mouse == id))
                || push.as_ref().is_some_and(|p| p.riders.contains(id));
            if carried {
                painter.rect_stroke(
                    bounds(board, *place),
                    3.,
                    Stroke::new(2., GREEN),
                    StrokeKind::Inside,
                );
            }
        }
        for (axis, guide) in guides.into_iter().enumerate() {
            let Some((line, ends)) = guide else { continue };
            let on = |k: usize, v: f32| board.center()[k] + v * board.size()[k] / 2000.;
            let ends = Rangef::new(on(1 - axis, ends.min), on(1 - axis, ends.max)).expand(6.);
            let stroke = Stroke::new(1., Color32::WHITE);
            if axis == 0 {
                painter.vline(on(0, line), ends, stroke);
            } else {
                painter.hline(ends, on(1, line), stroke);
            }
        }
        // Place the selected name first. If a device is too crowded for
        // text, its tooltip and the device selector still show its full name.
        for (rect, name) in names.into_iter().rev() {
            let max_width = (canvas.width() - 10.).clamp(1., 192.);
            let label = input_line(ui, &name, 12., max_width, INK);
            if let Some(bg) = label_rect(canvas, rect, label.size(), &taken) {
                painter.rect_filled(bg, 2., Color32::from_black_alpha(224));
                painter.galley(bg.min + Vec2::splat(1.), label, INK);
                taken.push(bg);
            }
        }
        self.drawn_preview_height = Some(height);
        self.placement = Some(next);
        self.push = push;
        self.carry = carry.filter(|_| ui.input(|i| i.pointer.primary_down()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn moving_an_extra_drawing_updates_all_its_layers_without_retargeting() {
        let target = Output::Product(0x26c);
        let mut editor = Canvas::default();
        let mut t = Timeline {
            positions: [(target, [-500, 0])].into(),
            extents: [(target, [600, 400])].into(),
            ..Default::default()
        };
        t.layers[0].target = Some(target);
        let mut copy = t.layers[0].clone();
        copy.instance = Some(Instance {
            number: 2,
            orientation: Orientation::Right,
            placement: Some(Placement {
                center: [400, 0],
                extent: [300, 450],
            }),
        });
        t.layers.extend([copy.clone(), copy]);
        let origins = editor.origins(&t, &Zones::new());
        let all = Drawing::all(&t, &origins);
        assert_eq!(all.len(), 2);
        let id = Drawing::of(&t.layers[1]).unwrap();
        editor.locate(&t.layers[1], &Zones::new());
        assert_eq!(editor.placement, Some(id));
        id.rotate(&mut t, Orientation::Right);
        assert_eq!(id.orientation(&t), Orientation::Inverted);
        assert_eq!(id.extent(&t), Some([450, 300]));
        id.store(
            &mut t,
            &origins,
            Placement {
                center: [800, 800],
                extent: [800, 600],
            },
            true,
        );
        assert_eq!(id.center(&t, &origins), [600, 700]);
        assert!(t.layers.iter().all(|l| l.target == Some(target)));
        assert_eq!(t.layers[1].instance, t.layers[2].instance);
        assert_eq!(t.orientation(target), Orientation::Upright);
        assert_eq!(t.positions[&target], [-500, 0]);
        assert_eq!(t.extents[&target], [600, 400]);
        editor.clipboard = vec![t.layers[0].clone()];
        editor.paste(&mut t, 1, None, false);
        assert_eq!(Drawing::of(&t.layers[1]), Some(id));
        editor.clipboard = vec![t.layers[1].clone()];
        editor.paste(&mut t, 0, Some(Output::Dock), false);
        assert_eq!(
            Drawing::of(&t.layers[0]),
            Some(Drawing::primary(Output::Dock))
        );
        t.validate().unwrap();
    }

    #[test]
    fn a_narrow_device_can_use_free_space_but_never_hides_a_neighbor() {
        let canvas = Rect::from_min_size(Pos2::ZERO, vec2(300., 220.));
        let narrow = Rect::from_min_size(pos2(260., 120.), vec2(15., 30.));
        let grip = Rect::from_center_size(narrow.right_bottom(), Vec2::splat(14.));
        let size = vec2(76., 16.);
        let first = label_rect(canvas, narrow, size, &[narrow, grip]).unwrap();
        assert!(canvas.contains_rect(first) && first.width() >= size.x);
        assert!(!first.intersects(grip) && !first.intersects(narrow));
        let second = label_rect(canvas, narrow, size, &[narrow, grip, first]).unwrap();
        assert!(!second.intersects(first));
        assert_eq!(label_rect(canvas, narrow, size, &[canvas]), None);
        assert_eq!(label_rect(canvas, narrow, vec2(400., 10.), &[]), None);
    }
    #[test]
    fn grip_drag_across_multiple_paints_commits_only_the_selected_rectangle() {
        let ctx = Context::default();
        let mut editor = Canvas::default();
        let a = Output::Product(0x78);
        let b = Output::Product(0x26c);
        let mut t = Timeline {
            positions: [(a, [-500, 0]), (b, [500, 0])].into(),
            extents: [(a, [400, 400])].into(),
            ..Default::default()
        };
        let mut draw = |t: &mut Timeline, events: Vec<Event>| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(720., 750.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    editor.arrange(
                        ui,
                        t,
                        &[(a, Vec::new()), (b, Vec::new())].into(),
                        &Maps::new(),
                    )
                },
            )
        };
        draw(&mut t, vec![]);
        let frame = draw(&mut t, vec![]);
        let corner = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Rect(r)
                    if r.fill == GREEN && r.rect.width() == 12. && r.rect.height() == 12. =>
                {
                    Some(r.rect.center())
                }
                _ => None,
            })
            .expect("primary resize handle");
        let mut interrupted = t.clone();
        let [hover, press, movement, release] =
            crate::ui::test_input::drag(corner, corner + vec2(60., 30.), PointerButton::Primary);
        draw(&mut interrupted, vec![hover, press]);
        draw(
            &mut interrupted,
            vec![Event::PointerMoved(corner + vec2(20., 10.))],
        );
        let held = interrupted.extents[&a];
        assert_ne!(held, t.extents[&a]);
        draw(
            &mut interrupted,
            vec![Event::WindowFocused(false), Event::WindowFocused(true)],
        );
        draw(&mut interrupted, vec![movement]);
        draw(&mut interrupted, vec![release]);
        assert_eq!(interrupted.extents[&a], held);
        draw(&mut t, vec![]);
        for button in [PointerButton::Secondary, PointerButton::Primary] {
            let [hover, press, movement, release] =
                crate::ui::test_input::drag(corner, corner + vec2(60., 30.), button);
            draw(&mut t, vec![hover, press]);
            for i in 1..=2 {
                draw(
                    &mut t,
                    vec![Event::PointerMoved(corner + i as f32 * vec2(20., 10.))],
                );
            }
            draw(&mut t, vec![movement]);
            draw(&mut t, vec![release, Event::PointerMoved(corner)]);
            draw(&mut t, vec![]);
            if button == PointerButton::Secondary {
                assert_eq!(t.extents[&a], [400, 400]);
            }
        }
        let [w, h] = t.extents[&a];
        assert!(w > 500 && h > 500, "failed to resize {:?}", t.extents);
        assert_eq!(t.positions[&a][0] - (w as i16 / 2), -700);
        assert_eq!(t.positions[&a][1] - (h as i16 / 2), -200);
        assert_eq!(t.positions[&b], [500, 0]);
        assert!(!t.extents.contains_key(&b));
        t.validate().unwrap();
    }

    const KEYS: Output = Output::Product(0x226);
    const MAT: Output = Output::Product(0xc00);
    const MOUSE: Output = Output::Product(0xaa);

    fn desk(
        ctx: &Context,
        e: &mut Canvas,
        t: &mut Timeline,
        events: Vec<Event>,
        m: Modifiers,
    ) -> FullOutput {
        e.tool = Tool::Move;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 900.))),
            events: [Event::ModifiersChanged(m)]
                .into_iter()
                .chain(events)
                .collect(),
            ..Default::default()
        };
        let zones = [KEYS, MAT, MOUSE].map(|d| (d, Vec::new())).into();
        crate::ui::offscreen_frame(ctx, input, |ui| {
            e.input(ui, t, &mut 0);
            e.arrange(ui, t, &zones, &Maps::new());
        })
    }
    fn place(ctx: &Context, id: Output) -> Rect {
        ctx.data(|m| m.get_temp(Id::new(("device-rect", id))))
            .unwrap()
    }
    /// The white lines on the board.
    fn lines(f: &FullOutput) -> usize {
        let white = |s: &Shape| matches!(s, Shape::LineSegment { stroke, .. } if stroke.color == Color32::WHITE);
        f.shapes.iter().filter(|s| white(&s.shape)).count()
    }
    fn arranged() -> Timeline {
        Timeline {
            positions: [(KEYS, [-600, 0]), (MAT, [300, 0]), (MOUSE, [320, 20])].into(),
            extents: [(KEYS, [600, 200]), (MAT, [500, 400]), (MOUSE, [60, 100])].into(),
            ..Default::default()
        }
    }

    #[test]
    fn snapping_lines_up_edges_and_centers_only_when_close() {
        let fixed = [footprint(Placement {
            center: [0, 0],
            extent: [100, 40],
        })];
        let at = |x, y| Placement {
            center: [x, y],
            extent: [100, 40],
        };
        let near = Vec2::splat(8.);
        let (to, guides) = snap(at(105, 3), false, &fixed, near);
        assert_eq!(to, at(100, 0));
        assert_eq!(guides[0].unwrap().0, 50.);
        assert!(guides[1].is_some());
        let (to, guides) = snap(at(300, 90), false, &fixed, near);
        assert_eq!((to, guides), (at(300, 90), [None, None]));
        // Lined up already: nothing moves, but the line still shows it.
        let (to, guides) = snap(at(0, 200), false, &fixed, near);
        assert_eq!(to, at(0, 200));
        assert!(guides[0].is_some() && guides[1].is_none());
        // An Ambient area never leaves the canvas to line up with a neighbor.
        let outside = [Rect::from_center_size(pos2(1000., 0.), vec2(100., 40.))];
        let (to, guides) = snap(at(950, 500), true, &outside, Vec2::splat(60.));
        assert_eq!(to, at(950, 500));
        assert_eq!(guides, [None, None]);
    }

    #[test]
    fn a_mouse_moves_with_its_mat_and_alone() {
        let t = arranged();
        let all = |t: &Timeline| {
            [KEYS, MAT, MOUSE]
                .map(Drawing::primary)
                .map(|id| {
                    let place = Placement {
                        center: id.center(t, &t.positions),
                        extent: id.extent(t).unwrap(),
                    };
                    (id, place)
                })
                .to_vec()
        };
        let places = all(&t);
        let with = riders(Drawing::primary(MAT), &places);
        assert_eq!(with, [places[2]]);
        assert!(riders(Drawing::primary(MOUSE), &places).is_empty());
        assert!(riders(Drawing::primary(KEYS), &places).is_empty());
        let mut away = places.clone();
        away[2].1.center = [-600, 0];
        assert!(riders(Drawing::primary(MAT), &away).is_empty());
    }

    #[test]
    fn arrow_keys_move_the_selected_device_and_what_lies_on_it() {
        let ctx = Context::default();
        let mut e = Canvas::default();
        let mut t = arranged();
        e.placement = Some(Drawing::primary(MAT));
        desk(&ctx, &mut e, &mut t, vec![], Modifiers::NONE);
        assert_eq!(t, arranged());
        let key = |key| vec![crate::ui::test_input::key(key)];
        desk(&ctx, &mut e, &mut t, key(Key::ArrowDown), Modifiers::NONE);
        assert_eq!(t.positions[&MAT], [300, 5]);
        assert_eq!(t.positions[&MOUSE], [320, 25]);
        assert_eq!(t.positions[&KEYS], [-600, 0]);
        let shift = vec![Event::Key {
            key: Key::ArrowLeft,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        }];
        desk(&ctx, &mut e, &mut t, shift, Modifiers::SHIFT);
        assert_eq!(t.positions[&MAT], [250, 5]);
        assert_eq!(t.positions[&MOUSE], [270, 25]);
        // The selected mouse moves alone.
        e.placement = Some(Drawing::primary(MOUSE));
        desk(&ctx, &mut e, &mut t, key(Key::ArrowUp), Modifiers::NONE);
        assert_eq!(t.positions[&MAT], [250, 5]);
        assert_eq!(t.positions[&MOUSE], [270, 20]);
        t.validate().unwrap();
    }

    #[test]
    fn a_dragged_mat_takes_its_mouse_along_and_escape_puts_both_back() {
        let ctx = Context::default();
        let mut e = Canvas::default();
        let mut t = arranged();
        e.placement = Some(Drawing::primary(MAT));
        desk(&ctx, &mut e, &mut t, vec![], Modifiers::ALT);
        desk(&ctx, &mut e, &mut t, vec![], Modifiers::ALT);
        // Hold the mat near its corner, beside the mouse.
        let hold = place(&ctx, MAT).left_top() + Vec2::splat(6.);
        let [hover, press, movement, release] =
            crate::ui::test_input::drag(hold, hold + vec2(-30., 20.), PointerButton::Primary);
        let escape = crate::ui::test_input::key(Key::Escape);
        for cancel in [true, false] {
            let start = t.clone();
            let mut step = |events| desk(&ctx, &mut e, &mut t, events, Modifiers::ALT);
            step(vec![hover.clone()]);
            step(vec![press.clone()]);
            step(vec![movement.clone()]);
            let outlined = |frame: &FullOutput, id| {
                let mouse = place(&ctx, id);
                frame.shapes.iter().any(|s| {
                    matches!(&s.shape, Shape::Rect(r) if r.rect == mouse
                        && r.stroke == Stroke::new(2., GREEN))
                })
            };
            let held = step(vec![]);
            assert!(outlined(&held, MOUSE));
            assert!(!outlined(&held, KEYS));
            if cancel {
                step(vec![escape.clone()]);
            }
            step(vec![release.clone()]);
            assert!(!outlined(&step(vec![]), MOUSE));
            if cancel {
                assert_eq!(t, start);
                continue;
            }
            let by = |id| {
                let (to, from): ([i16; 2], [i16; 2]) = (t.positions[&id], start.positions[&id]);
                [to[0] - from[0], to[1] - from[1]]
            };
            assert!(by(MAT)[0] < -20 && by(MAT)[1] > 20, "{:?}", by(MAT));
            assert_eq!(by(MOUSE), by(MAT));
            assert_eq!(by(KEYS), [0, 0]);
            t.validate().unwrap();
        }
    }

    #[test]
    fn a_drag_snaps_and_shows_the_line_and_alt_places_freely() {
        for (m, snaps) in [(Modifiers::NONE, true), (Modifiers::ALT, false)] {
            let ctx = Context::default();
            let mut e = Canvas::default();
            let mut t = arranged();
            desk(&ctx, &mut e, &mut t, vec![], m);
            desk(&ctx, &mut e, &mut t, vec![], m);
            let hold = place(&ctx, MAT).left_top() + Vec2::splat(6.);
            let events =
                crate::ui::test_input::drag(hold, hold + vec2(-20., 5.), PointerButton::Primary);
            let [hover, press, movement, release] = events.map(|event| vec![event]);
            desk(&ctx, &mut e, &mut t, hover, m);
            desk(&ctx, &mut e, &mut t, press, m);
            let shown = desk(&ctx, &mut e, &mut t, movement, m);
            assert_eq!(lines(&shown) > 0, snaps);
            let shown = desk(&ctx, &mut e, &mut t, release, m);
            assert_eq!(lines(&shown), 0);
            // In line with the middle of the keyboard, or a little below it.
            assert!(t.positions[&MAT][0] < 290);
            assert_eq!(t.positions[&MAT][1] == 0, snaps, "{:?}", t.positions);
            let offset = t.positions[&MOUSE][1] - t.positions[&MAT][1];
            assert_eq!(offset, 20);
        }
    }

    #[test]
    fn a_mouse_is_dragged_off_its_mat_while_another_device_is_selected() {
        let ctx = Context::default();
        let mut e = Canvas::default();
        let mut t = arranged();
        e.placement = Some(Drawing::primary(KEYS));
        let m = Modifiers::ALT;
        desk(&ctx, &mut e, &mut t, vec![], m);
        desk(&ctx, &mut e, &mut t, vec![], m);
        let hold = place(&ctx, MOUSE).center_top() + vec2(0., 3.);
        for event in
            crate::ui::test_input::drag(hold, hold + vec2(40., -30.), PointerButton::Primary)
        {
            desk(&ctx, &mut e, &mut t, vec![event], m);
        }
        assert_eq!(t.positions[&MAT], [300, 0]);
        assert!(t.positions[&MOUSE][0] > 340 && t.positions[&MOUSE][1] < 0);
        assert_eq!(e.placement, Some(Drawing::primary(MOUSE)));
    }

    #[test]
    fn a_selected_mat_can_be_reached_under_a_large_mouse() {
        let all = |mouse: [u16; 2]| {
            let t = arranged();
            [KEYS, MAT, MOUSE].map(|id| {
                let center = t.positions[&id];
                let extent = if id == MOUSE { mouse } else { t.extents[&id] };
                (Drawing::primary(id), Placement { center, extent })
            })
        };
        let board = Rect::from_min_size(Pos2::ZERO, vec2(660., 400.));
        let order = |mouse, focus| {
            let order = stack(&all(mouse), Drawing::primary(focus), board);
            order.iter().map(|d| d.target).collect::<Vec<_>>()
        };
        let small = [60, 100];
        assert_eq!(order(small, KEYS), [MAT, MOUSE, KEYS]);
        assert_eq!(order(small, MAT), [KEYS, MAT, MOUSE]);
        assert_eq!(order(small, MOUSE), [MAT, KEYS, MOUSE]);
        assert_eq!(order([480, 380], MAT), [KEYS, MOUSE, MAT]);
    }

    #[test]
    fn holding_a_device_without_moving_changes_nothing() {
        let ctx = Context::default();
        let mut e = Canvas::default();
        let mut t = arranged();
        // Close enough to the middle of the keyboard to snap.
        t.positions.insert(MAT, [300, 5]);
        let start = t.clone();
        let plain = Modifiers::NONE;
        desk(&ctx, &mut e, &mut t, vec![], plain);
        desk(&ctx, &mut e, &mut t, vec![], plain);
        let hold = place(&ctx, MAT).left_top() + Vec2::splat(6.);
        let away = hold + vec2(30., 0.);
        let [hover, press, movement, _] =
            crate::ui::test_input::drag(hold, away, PointerButton::Primary);
        desk(&ctx, &mut e, &mut t, vec![hover], plain);
        desk(&ctx, &mut e, &mut t, vec![press], plain);
        for _ in 0..90 {
            desk(&ctx, &mut e, &mut t, vec![], plain);
        }
        assert!(e.carry.is_some(), "holding starts a drag");
        assert_eq!(t, start);
        // Once it has moved, it can also go back to where it was.
        desk(&ctx, &mut e, &mut t, vec![movement], Modifiers::ALT);
        assert_ne!(t, start);
        let back = vec![Event::PointerMoved(hold + vec2(1., 0.))];
        desk(&ctx, &mut e, &mut t, back, Modifiers::ALT);
        let x = t.positions[&MAT][0];
        assert!((300..310).contains(&x), "{x}");
    }

    fn arrow(pressed: bool) -> Vec<Event> {
        vec![Event::Key {
            key: Key::ArrowLeft,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        }]
    }

    #[test]
    fn a_mat_sliding_past_a_mouse_does_not_pick_it_up() {
        let ctx = Context::default();
        let mut e = Canvas::default();
        let mut t = arranged();
        t.positions.insert(MOUSE, [-20, 0]);
        e.placement = Some(Drawing::primary(MAT));
        let shift = Modifiers::SHIFT;
        desk(&ctx, &mut e, &mut t, vec![], shift);
        for _ in 0..6 {
            desk(&ctx, &mut e, &mut t, arrow(true), shift);
        }
        assert_eq!(t.positions[&MAT], [0, 0]);
        assert_eq!(t.positions[&MOUSE], [-20, 0]);
        // A new press starts with the mouse on the mat.
        desk(&ctx, &mut e, &mut t, arrow(false), Modifiers::NONE);
        desk(&ctx, &mut e, &mut t, arrow(true), shift);
        assert_eq!(t.positions[&MAT], [-50, 0]);
        assert_eq!(t.positions[&MOUSE], [-70, 0]);
    }

    #[test]
    fn a_mat_and_its_mouse_stop_together_at_the_edge() {
        let ctx = Context::default();
        let mut e = Canvas::default();
        let mut t = arranged();
        // The mouse hangs over the left edge of the mat.
        t.positions.insert(MAT, [-600, 300]);
        t.positions.insert(MOUSE, [-840, 320]);
        e.placement = Some(Drawing::primary(MAT));
        let shift = Modifiers::SHIFT;
        desk(&ctx, &mut e, &mut t, vec![], shift);
        for _ in 0..10 {
            desk(&ctx, &mut e, &mut t, arrow(true), shift);
        }
        assert_eq!(t.positions[&MOUSE], [-970, 320]);
        assert_eq!(t.positions[&MAT], [-730, 300]);
        t.validate().unwrap();
    }

    #[test]
    fn escape_with_the_release_puts_devices_back_and_stays_in_move() {
        let escape = || crate::ui::test_input::key(Key::Escape);
        for late in [false, true] {
            let ctx = Context::default();
            let mut e = Canvas::default();
            let mut t = arranged();
            let m = Modifiers::NONE;
            desk(&ctx, &mut e, &mut t, vec![], m);
            desk(&ctx, &mut e, &mut t, vec![], m);
            let hold = place(&ctx, MAT).left_top() + Vec2::splat(6.);
            let [hover, press, movement, release] =
                crate::ui::test_input::drag(hold, hold + vec2(-30., 40.), PointerButton::Primary);
            for event in [hover, press, movement] {
                desk(&ctx, &mut e, &mut t, vec![event], m);
            }
            assert_ne!(t, arranged());
            let both = if late {
                vec![release, escape()]
            } else {
                vec![escape(), release]
            };
            desk(&ctx, &mut e, &mut t, both, m);
            assert_eq!(t, arranged());
            assert!(e.tool == Tool::Move);
            // Still held: egui reports it again.
            desk(&ctx, &mut e, &mut t, vec![escape()], m);
            assert!(e.tool == Tool::Move);
            let mut up = escape();
            if let Event::Key { pressed, .. } = &mut up {
                *pressed = false;
            }
            desk(&ctx, &mut e, &mut t, vec![up], m);
            desk(&ctx, &mut e, &mut t, vec![escape()], m);
            assert!(e.tool == Tool::Select);
            assert_eq!(t, arranged());
        }
    }

    #[test]
    fn unsized_devices_keep_legacy_centers_and_tiny_footprints_still_have_a_move_target() {
        let canvas = Rect::from_min_size(Pos2::ZERO, vec2(260., 260.));
        let space = canvas.shrink(26.);
        let original = Placement {
            center: [1000, -1000],
            extent: [1000, 500],
        };
        let visible = board(space, [original].into_iter());
        assert!(space.expand(0.01).contains_rect(bounds(visible, original)));
        assert_eq!(moved(original, Vec2::ZERO, false), original);
        assert_eq!(
            moved(original, vec2(-3000., 3000.), false).center,
            [-1000, 1000]
        );
        let mut t = Timeline::default();
        let p = Output::Mouse;
        let single = Placement {
            center: [-800, 300],
            extent: [2000, 2000],
        };
        let positions = [(p, single.center)].into();
        record(
            &mut t,
            &positions,
            p,
            moved(single, vec2(0., 100.), false),
            false,
        );
        assert_eq!(t.positions[&p], [-800, 400]);
        assert!(t.extents.is_empty());
        record(
            &mut t,
            &positions,
            p,
            moved(single, vec2(100., -80.), false),
            false,
        );
        assert_eq!(t.positions[&p], [-700, 220]);
        t.validate().unwrap();
        // Explicitly sizing the same device is still fully bounded.
        record(&mut t, &positions, p, single, true);
        assert_eq!(t.positions[&p], [0, 0]);
        t.validate().unwrap();
        for center in [[999, 999], [-1000, -1000], [100, -100]] {
            let tiny = bounds(
                space,
                Placement {
                    center,
                    extent: [1, 1],
                },
            );
            let (body, grip) = handles(tiny, canvas);
            assert!(body.contains(tiny.center()) && !grip.contains(tiny.center()));
            assert!(canvas.contains_rect(grip));
        }
    }

    #[test]
    fn resize_keeps_the_far_corner_and_moves_never_move_unrelated_layers() {
        let place = Placement {
            center: [-500, 0],
            extent: [1000, 400],
        };
        let resized = moved(place, vec2(-200., 100.), true);
        assert_eq!(
            resized,
            Placement {
                center: [-600, 50],
                extent: [800, 500]
            }
        );
        let far = moved(resized, vec2(4000., 4000.), false);
        assert_eq!(far.constrained().center, [600, 750]);
        assert_eq!(moved(place, vec2(-3000., -3000.), true).extent, [1, 1]);
        let mut t = Timeline::default();
        let original = t.clone();
        let placements = [(Output::Mouse, place.center), (Output::Dock, [500, 0])].into();
        record(&mut t, &placements, Output::Mouse, resized, true);
        assert!(t.validate().is_ok());
        assert_eq!(t.positions[&Output::Dock], [500, 0]);
        assert_eq!(t.layers, original.layers);
        assert_eq!(t.extents.len(), 1);
    }
}

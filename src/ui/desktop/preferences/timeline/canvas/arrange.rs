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

fn handles(rect: Rect, canvas: Rect) -> (Rect, Rect) {
    let body = Rect::from_center_size(rect.center(), rect.size().max(Vec2::splat(22.)));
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

fn field<T: eframe::egui::emath::Numeric>(
    ui: &mut Ui,
    name: &str,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
) -> bool {
    let width = (text_width(ui, name, 14.) + 6.).clamp(62., 164.);
    ui.allocate_ui_with_layout(
        vec2(width, 50.),
        eframe::egui::Layout::top_down(Align::Min),
        |ui| {
            ui.weak(name);
            ui.add_sized(vec2(width, 28.), numeric_drag(value, range, |field| field))
                .changed()
        },
    )
    .inner
}

impl Canvas {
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
        let mut current = placement(focus, t, &origins);
        ui.horizontal_wrapped(|ui| {
            let mut adjust = false;
            let mut size = false;
            for (i, key) in ["X", "Y"].into_iter().enumerate() {
                adjust |= field(ui, key, &mut current.center[i], -1000..=1000);
            }
            for (i, key) in ["Width", "Height"].into_iter().enumerate() {
                size |= field(ui, tr(key), &mut current.extent[i], 1..=2000);
            }
            if size || adjust {
                let sized = size || focus.extent(t).is_some();
                focus.store(t, &origins, current, sized);
                if let Some(&center) = t.positions.get(&focus.target) {
                    origins.insert(focus.target, center);
                }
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
        let board = board(
            available,
            drawings.iter().map(|&id| placement(id, t, &origins)),
        );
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
        let mut order: Vec<_> = drawings.into_iter().filter(|&id| id != focus).collect();
        order.push(focus);
        let mut next = focus;
        let mut names = Vec::new();
        let mut taken = Vec::new();
        for id in order {
            let place = placement(id, t, &origins);
            let rect = bounds(board, place);
            // Very thin strips and older scenes with an edge at the canvas
            // border need a reachable hit area, independent of LED geometry.
            let (body, grip) = handles(rect, canvas);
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
                let key = response.id.with("drag-origin");
                if primary
                    && response.drag_started()
                    && let Some(origin) = ui.input(|i| i.pointer.press_origin())
                {
                    ui.data_mut(|m| m.insert_temp(key, (place, origin, board.size())));
                }
                if primary
                    && (response.dragged() || response.drag_stopped())
                    && let Some((start, origin, scale)) =
                        ui.data(|m| m.get_temp::<(Placement, Pos2, Vec2)>(key))
                    && let Some(at) =
                        edit_position(response).or_else(|| ui.ctx().pointer_interact_pos())
                {
                    let delta = (at - origin) * 2000. / scale;
                    let sized = id.extent(t).is_some();
                    let changed = moved(start, delta, resizing);
                    if changed != place {
                        id.store(t, &origins, changed, sized || resizing);
                    }
                }
                if response.drag_stopped() {
                    ui.data_mut(|m| m.remove::<(Placement, Pos2, Vec2)>(key));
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

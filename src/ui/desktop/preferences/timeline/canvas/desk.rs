//! All devices together at approximate relative sizes. This only draws the
//! saved positions. They also steer waves and Ambient, so nothing here
//! changes them. That's what Move is for.
use super::arrange::{Drawing, label_rect};
use super::*;
use crate::studio::Orientation;
use crate::ui::style::input_line;

/// Size of a device without a drawing at 100%.
const PLAIN: Vec2 = vec2(150., 70.);
/// Space between neighbors at 100%.
const GAP: f32 = 26.;
/// The smallest area to click or drop on, however small the device is.
const REACH: f32 = 22.;
/// Devices that were both saved closer than this lie on top of each other on
/// purpose, like a mouse on its mat.
const CLOSE: f32 = 200.;

/// Selecting lights, from the press to the release.
pub(super) struct Sweep {
    origin: Pos2,
    from: Option<Drawing>,
    initial: Option<Picks>,
    op: Op,
}

struct Model<'a> {
    board: Board<'a>,
    art: art::Drawing<'static>,
    bounds: Rect,
    /// Its lights can be chosen here.
    editable: bool,
}
struct Item<'a> {
    drawing: Drawing,
    /// None for a device that reports only zones, or an unknown layout.
    shape: Option<Model<'a>>,
    turn: Orientation,
    size: Vec2,
    center: Pos2,
}
impl Item<'_> {
    fn body(&self, origin: Pos2, zoom: f32) -> Rect {
        Rect::from_center_size(origin + self.center.to_vec2() * zoom, self.size * zoom)
    }
    fn view(&self, shape: &Model<'_>, body: Rect, zoom: f32) -> art::View {
        let scale = unit(shape.board.layout) * zoom;
        art::View::centered(body.center(), shape.bounds, scale, self.turn)
    }
    /// The drawing in which single lights or zones can be chosen.
    fn lights(&self) -> Option<&Board<'_>> {
        self.shape.as_ref().filter(|s| s.editable).map(|s| &s.board)
    }
    fn holds(&self, picks: &Picks) -> bool {
        Drawing::of(&picks.cover) == Some(self.drawing)
            && match self.lights() {
                Some(board) => board.id == picks.layout && !picks.cells.is_empty(),
                None => picks.cells.is_empty(),
            }
    }
    /// A layer for this whole drawing.
    fn whole(&self, t: &Timeline) -> Layer {
        let mut l = whole_device(Some(self.drawing.target));
        l.instance = self.drawing.extra(t);
        l
    }
    fn pick(&self, t: &Timeline, cells: Set) -> Option<Picks> {
        let cover = self.whole(t);
        match self.lights() {
            Some(board) => board.pick(&cover, cells),
            // Without lights to choose from, only the whole device.
            None => Some(Picks {
                target: self.drawing.target,
                layout: 0,
                cells: Set::new(),
                whole: true,
                cover,
            }),
        }
    }
    /// The selection after a click or a box on this device.
    fn select(&self, t: &Timeline, initial: &Option<Picks>, op: Op, hits: &Set) -> Option<Picks> {
        let prior = initial.as_ref().filter(|p| self.holds(p));
        // Adding or removing lights never moves the selection to this device.
        if prior.is_none() && (op == Op::Remove || op == Op::Add && initial.is_some()) {
            return initial.clone();
        }
        if self.lights().is_none() {
            let off = op == Op::Remove || op == Op::Toggle && prior.is_some();
            return if off { None } else { self.pick(t, Set::new()) };
        }
        let cells = prior.map_or_else(Set::new, |p| p.cells.clone());
        self.pick(t, op.apply(&cells, hits))
    }
}

/// Points at 100% for one unit of a layout. Every layout has its own unit.
pub(super) fn unit(layout: &Layout) -> f32 {
    f32::from(layout.design_size.max(1)) / 4096.
}

struct Spot {
    at: Pos2,
    size: Vec2,
    /// Placed in Move, not by default.
    saved: bool,
}

/// How far to spread the positions, so that neighbors just fit beside each
/// other at their designed sizes.
fn spread(spots: &[Spot]) -> Vec2 {
    let mut by = Vec2::ZERO;
    for (i, a) in spots.iter().enumerate() {
        for b in &spots[..i] {
            let apart = (a.at - b.at).abs();
            if apart.max_elem() < CLOSE {
                continue;
            }
            // One axis is enough to keep them apart. Take the nearer one.
            let need = ((a.size + b.size) * 0.5 + Vec2::splat(GAP)) / apart.max(Vec2::splat(0.1));
            let axis = usize::from(need.y < need.x);
            by[axis] = by[axis].max(need[axis]);
        }
    }
    let largest = spots.iter().map(|s| s.size.max_elem()).fold(0., f32::max);
    match (by.x > 0., by.y > 0.) {
        (true, true) => by,
        (true, false) => Vec2::splat(by.x),
        (false, true) => Vec2::splat(by.y),
        (false, false) => Vec2::splat((largest + GAP) / 1000.),
    }
}

/// Where the devices are drawn at 100%. One that has no saved place yet moves
/// beside those it would cover.
fn places(spots: &[Spot]) -> Vec<Pos2> {
    let by = spread(spots);
    let mut at = spots
        .iter()
        .map(|s| (s.at.to_vec2() * by).to_pos2())
        .collect::<Vec<_>>();
    for (i, spot) in spots.iter().enumerate() {
        if spot.saved {
            continue;
        }
        loop {
            let own = Rect::from_center_size(at[i], spot.size);
            let right = (0..spots.len())
                .filter(|&k| k < i || spots[k].saved)
                .map(|k| Rect::from_center_size(at[k], spots[k].size))
                .filter(|r| r.intersects(own))
                .map(|r| r.right())
                .reduce(f32::max);
            let Some(right) = right else { break };
            at[i].x = right + GAP + spot.size.x * 0.5;
        }
    }
    at
}

/// The device in front at this point. However small it is, it can be reached.
fn in_front(bodies: &[Rect], at: Pos2) -> Option<usize> {
    (0..bodies.len()).rev().find(|&i| {
        let size = bodies[i].size().max(Vec2::splat(REACH));
        Rect::from_center_size(bodies[i].center(), size).contains(at)
    })
}

/// Where the middle of the saved canvas is on screen.
fn origin(frame: Rect, pan: Vec2, all: Rect, zoom: f32) -> Pos2 {
    frame.center() + pan - all.center().to_vec2() * zoom
}
fn extent(items: &[Item<'_>]) -> Rect {
    let bodies = items.iter().map(|i| i.body(Pos2::ZERO, 1.));
    bodies.fold(Rect::NOTHING, |all, r| all.union(r))
}

impl Canvas {
    /// Every drawing in its place, from the back to the front.
    fn desk_items<'a>(&self, t: &Timeline, zones: &'a Zones, maps: &'a Maps) -> Vec<Item<'a>> {
        let origins = self.origins(t, zones);
        let mut items = Drawing::all(t, &origins)
            .into_iter()
            .map(|drawing| {
                let target = drawing.target;
                let turn = drawing.orientation(t);
                let shape = self.overview_map(target, maps, t).map(|layout| {
                    // An ARGB controller reports the lights of its own ports,
                    // which differ from the built-in drawing.
                    let board = snapshot(self, t, zones, maps, target)
                        .and_then(|s| s.board(s.id, self.offline_keys));
                    let layout = board.as_ref().map_or(layout, |b| b.layout);
                    let art = art::for_layout(layout);
                    let [w, h] = layout.size.map(f32::from);
                    let logical = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
                    let bounds = art.bounds().map_or(logical, |r| r.union(logical));
                    let editable = board.as_ref().is_some_and(Board::editable);
                    Model {
                        board: board.unwrap_or_else(|| Board {
                            target,
                            id: saved_layout(t, target).unwrap_or(0),
                            layout,
                            pixels: layout.individual_lights(),
                            guessed: false,
                            zones: device_zones(target, zones),
                        }),
                        art,
                        bounds,
                        editable,
                    }
                });
                let size = shape.as_ref().map_or(PLAIN, |s| {
                    let size = s.bounds.size() * unit(s.board.layout);
                    let [w, h] = turn.size([size.x, size.y]);
                    vec2(w, h)
                });
                let [x, y] = drawing.center(t, &origins).map(f32::from);
                Item {
                    drawing,
                    shape,
                    turn,
                    size,
                    center: pos2(x, y),
                }
            })
            .collect::<Vec<_>>();
        let spots = items.iter().map(|i| Spot {
            at: i.center,
            size: i.size,
            saved: i.drawing.placed(t),
        });
        let at = places(&spots.collect::<Vec<_>>());
        for (item, at) in items.iter_mut().zip(at) {
            item.center = at;
        }
        // Small devices lie on large ones.
        items.sort_by(|a, b| (b.size.x * b.size.y).total_cmp(&(a.size.x * a.size.y)));
        items
    }

    pub(super) fn desk(
        &mut self,
        ui: &mut Ui,
        t: &Timeline,
        zones: &Zones,
        maps: &Maps,
        preview: (u32, Option<u8>),
    ) {
        let (position, battery) = preview;
        // Turning an effect off on a part of one device would end it on all
        // the others, so Delete does nothing here.
        self.clear = false;
        let items = self.desk_items(t, zones, maps);
        self.picks.take_if(|p| !items.iter().any(|i| i.holds(p)));
        if items.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let mut show = !self.no_names;
            if ui.checkbox(&mut show, tr("Device names")).changed() {
                self.no_names = !show;
            }
            self.all_devices_drop(ui);
        });
        let size = vec2(ui.available_width(), self.display_height(ui));
        self.drawn_preview_height = Some(size.y);
        let (frame, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let p = ui.painter_at(frame);
        p.rect_filled(frame, 5, Color32::from_gray(11));
        let all = extent(&items);
        // Leave room for the names below the devices.
        let room = (size - vec2(28., 52.)).max(Vec2::splat(20.));
        self.fit = (room.x / all.width())
            .min(room.y / all.height())
            .clamp(0.01, 1.5);
        let panning = self.hand
            || ui.input(|i| i.key_down(Key::Space)) && ui.ctx().memory(|m| m.focused().is_none());
        let zoom = self.navigate(ui, &response, all.size(), panning);
        let origin = origin(frame, self.pan, all, zoom);
        let bodies = items
            .iter()
            .map(|i| i.body(origin, zoom))
            .collect::<Vec<_>>();
        // A name counts as its device. Without room for it there's the tooltip.
        let mut names = vec![None; items.len()];
        if !self.no_names {
            let mut taken = bodies.clone();
            for (i, item) in items.iter().enumerate().rev() {
                let width = bodies[i].width().clamp(90., 220.);
                let text = input_line(ui, &item.drawing.name(), 12., width, INK);
                if let Some(rect) = label_rect(frame, bodies[i], text.size(), &taken) {
                    taken.push(rect);
                    names[i] = Some((rect, text));
                }
            }
        }
        let under = |at: Pos2| {
            let name = |i: usize| names[i].as_ref().is_some_and(|(r, _)| r.contains(at));
            in_front(&bodies, at).or_else(|| (0..items.len()).rev().find(|&i| name(i)))
        };
        let views = items
            .iter()
            .zip(&bodies)
            .map(|(i, &body)| i.shape.as_ref().map(|s| i.view(s, body, zoom)))
            .collect::<Vec<_>>();
        let rects = items
            .iter()
            .zip(&views)
            .map(|(i, view)| match (&i.shape, view) {
                (Some(s), Some(view)) => display_cells(s.board.layout, *view),
                _ => Vec::new(),
            })
            .collect::<Vec<_>>();
        let light = |i: usize, at: Pos2| {
            let (shape, view) = items[i].shape.as_ref().zip(views[i])?;
            hit_cell(&rects[i], &shape.art, at, view)
        };

        let pointer = edit_position(&response);
        let primary = primary_pointer(&response);
        let enabled = ui.is_enabled() && !panning;
        if enabled
            && primary
            && (response.drag_started() || response.clicked())
            && let Some(at) = ui.input(|i| i.pointer.press_origin()).or(pointer)
        {
            self.sweep = Some(Sweep {
                origin: at,
                from: under(at).map(|i| items[i].drawing),
                initial: self.picks.clone(),
                op: Op::from(ui.input(|i| i.modifiers), false),
            });
        }
        if panning {
            self.sweep = None;
        }
        let mut marquee = None;
        if enabled
            && primary
            && let Some(sweep) = &self.sweep
            && let Some(at) = pointer
        {
            let area = Rect::from_two_pos(sweep.origin, at);
            let hit = if area.size().length() < 3. {
                // A click beside the lights selects all of them.
                under(at).map(|i| {
                    let all = || rects[i].iter().map(|(c, _)| c.id).collect::<Set>();
                    let cells = light(i, at).map(|c| Set::from([c.id]));
                    (i, cells.unwrap_or_else(all))
                })
            } else {
                marquee = Some(area);
                let hits = |i: usize| match (&items[i].shape, views[i]) {
                    (Some(s), Some(view)) => marquee_hits(&rects[i], &s.art, area, view),
                    _ => Set::new(),
                };
                let hit = |i: usize| {
                    let cells = hits(i);
                    let plain = items[i].lights().is_none() && bodies[i].intersects(area);
                    (!cells.is_empty() || plain).then_some((i, cells))
                };
                // A layer covers lights of one device. With a modifier stay on
                // the one that has the selection. Otherwise take the one where
                // the drag began, or the one with the most lights.
                let held = sweep.initial.as_ref().filter(|_| sweep.op != Op::Set);
                held.and_then(|p| items.iter().position(|i| i.holds(p)))
                    .and_then(hit)
                    .or_else(|| {
                        (0..items.len())
                            .filter(|&i| sweep.from.is_none_or(|d| d == items[i].drawing))
                            .filter_map(hit)
                            .max_by_key(|(_, cells)| cells.len())
                    })
            };
            self.picks = match hit {
                Some((i, cells)) => items[i].select(t, &sweep.initial, sweep.op, &cells),
                None if sweep.op == Op::Set => None,
                None => sweep.initial.clone(),
            };
        }
        if !primary || !ui.input(|i| i.pointer.primary_down()) {
            self.sweep = None;
        }
        self.picks_shown = self.picks.is_some();

        let hot = response.hover_pos().filter(|_| !panning).and_then(under);
        let mut landing = None;
        let mut onto_picks = false;
        if let Some(kind) = response.dnd_hover_payload::<Kind>() {
            let at = ui.input(|i| i.pointer.interact_pos());
            let device = at.and_then(under);
            let chosen = device
                .zip(at)
                .and_then(|(i, at)| {
                    let cell = light(i, at)?.id;
                    let picks = self.picks.as_ref().filter(|p| items[i].holds(p))?;
                    picks.cells.contains(&cell).then_some(picks)
                })
                .map(|picks| picks.cover(*kind));
            onto_picks = chosen.is_some();
            landing = device.filter(|_| !onto_picks);
            if let Some(i) = device
                && primary_drop(ui)
                && let Some(kind) = response.dnd_release_payload::<Kind>()
            {
                let cover = chosen.unwrap_or_else(|| {
                    // Name its individual lights, as All does on the open device.
                    let cells = rects[i].iter().map(|(c, _)| c.id).collect();
                    let picks = items[i].pick(t, cells);
                    picks.map_or_else(|| items[i].whole(t), |p| p.cover(*kind))
                });
                self.dropped = Some((*kind, cover));
            }
        }

        for (i, item) in items.iter().enumerate() {
            let body = bodies[i];
            if !body.expand(4.).intersects(frame) {
                continue;
            }
            let target = item.drawing.target;
            let on = landing == Some(i) || landing.is_none() && hot == Some(i);
            let chosen =
                item.lights().is_none() && self.picks.as_ref().is_some_and(|p| item.holds(p));
            let edge = match (on, chosen) {
                (_, true) => Color32::WHITE,
                (true, _) => GREEN,
                _ => EDGE,
            };
            p.rect_filled(
                body.expand(3.),
                4,
                Color32::from_gray(if on { 34 } else { 24 }),
            );
            let width = if landing == Some(i) { 2. } else { 1. };
            p.rect_stroke(
                body.expand(3.),
                4,
                Stroke::new(width, edge),
                StrokeKind::Outside,
            );
            let selected = self.preview(ui, t.selected(target));
            let (Some(shape), Some(view)) = (&item.shape, views[i]) else {
                if selected.matrix_layout().is_none() {
                    let list = device_zones(target, zones);
                    self.zone_overview(&p, body, &selected, &list, preview);
                }
                continue;
            };
            // The frame around each device already marks its area.
            paint::body(&p, &shape.art, view, None);
            let lights = paint::Lights::new(shape.board.layout);
            let board = &shape.board;
            let picks = self.picks.as_ref().filter(|p| item.holds(p));
            let per_cell = selected.matrix_layout().is_some()
                || board.layout.preview_only()
                || selected.reactive();
            let mut zone_colors = BTreeMap::new();
            for (c, r) in &rects[i] {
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
                let stroke = if picks.is_some_and(|p| p.cells.contains(&c.id)) {
                    Stroke::new(if onto_picks { 2.5 } else { 1.5 }, Color32::WHITE)
                } else {
                    Stroke::NONE
                };
                lights.draw(&p, &shape.art, view, (*c, *r), color, stroke);
            }
        }
        if let Some(area) = marquee {
            p.rect_filled(area, 0, Color32::from_rgba_unmultiplied(68, 215, 44, 40));
            p.rect_stroke(area, 0, Stroke::new(1., GREEN), StrokeKind::Inside);
        }
        for (rect, text) in names.iter().flatten() {
            p.rect_filled(*rect, 2, Color32::from_black_alpha(224));
            p.galley(rect.min + Vec2::splat(1.), text.clone(), INK);
        }
        if response.hovered() || response.dragged() {
            ui.ctx()
                .set_cursor_icon(match (panning, response.dragged()) {
                    (true, true) => CursorIcon::Grabbing,
                    (true, false) => CursorIcon::Grab,
                    _ => CursorIcon::Crosshair,
                });
        }
        if enabled && let Some(i) = hot {
            // Two quick clicks on different devices are not a double click. After
            // one elsewhere, egui counts the second click here as the third.
            let again = self.tapped == Some(items[i].drawing);
            // With a modifier, quick clicks on one light only change the selection.
            let plain = Op::from(ui.input(|i| i.modifiers), false) == Op::Set;
            let open = again
                && plain
                && (response.double_clicked_by(PointerButton::Primary)
                    || response.triple_clicked_by(PointerButton::Primary));
            if response.clicked() {
                self.tapped = Some(items[i].drawing);
            }
            let (target, name) = (items[i].drawing.target, items[i].drawing.name());
            // A layer for all devices opens only what is connected. With an
            // unknown layout the device opens on the one shown for it.
            let drawn = || {
                items[i].shape.is_some()
                    || snapshot(self, t, zones, maps, target).is_some_and(|s| s.map(s.id).is_some())
            };
            let open = open && zones.contains_key(&target) && drawn();
            response.on_hover_text(name);
            if open {
                self.focus_target(target);
            }
        }
    }
}

/// The buttons above the desk. A selection is on one device, so the effect
/// can only move there as a whole or play everywhere.
pub(in super::super) fn quick(ui: &mut Ui, l: &mut Layer, picks: &Option<Picks>) {
    let whole = !l.selection_cleared() && l.mask.is_empty() && l.pixels.is_none();
    if ui
        .add_enabled(!whole, Button::new(tr("Everything")).small())
        .on_hover_text(tr("Play this effect on every light"))
        .clicked()
    {
        l.select_all();
    }
    if ui
        .add_enabled(picks.is_some(), Button::new(tr("Only here")).small())
        .on_hover_text(tr("Play this effect on the selected lights only"))
        .clicked()
        && let Some(picks) = picks
    {
        picks.apply(l);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_keep_their_real_relative_size_and_rotation() {
        let (keys, mouse) = (Output::Product(0x226), Output::Product(0xaa));
        let zones = Zones::from([(keys, vec![(5, "Backlight")]), (mouse, vec![(1, "Logo")])]);
        let maps = Maps::new();
        let mut t = Timeline::default();
        let size = |t: &Timeline, target| {
            let items = Canvas::default().desk_items(t, &zones, &maps);
            let item = items.iter().find(|i| i.drawing.target == target).unwrap();
            let shape = item.shape.as_ref().expect("a drawing");
            let real = shape.bounds.size() * unit(shape.board.layout);
            (item.size, real)
        };
        let (large, real) = size(&t, keys);
        assert_eq!(large, real);
        let (small, real) = size(&t, mouse);
        assert_eq!(small, real);
        assert!(large.x > small.x * 2., "{large:?} {small:?}");
        t.rotate(keys, Orientation::Right);
        assert_eq!(size(&t, keys).0, vec2(large.y, large.x));
        assert_eq!(size(&t, mouse).0, small);
    }

    fn spot(x: f32, y: f32, size: Vec2, saved: bool) -> Spot {
        Spot {
            at: pos2(x, y),
            size,
            saved,
        }
    }
    fn placed(spots: &[Spot]) -> Vec<Rect> {
        places(spots)
            .iter()
            .zip(spots)
            .map(|(at, s)| Rect::from_center_size(*at, s.size))
            .collect()
    }

    #[test]
    fn neighbors_fit_beside_each_other_and_a_mouse_stays_on_its_mat() {
        let sizes = [vec2(900., 300.), vec2(120., 200.), vec2(700., 560.), PLAIN];
        for count in 1..=12 {
            let ids = (0..count).map(Output::Product).collect();
            let at = crate::studio::ambient::origins(&ids, &BTreeMap::new());
            let spots = at
                .values()
                .enumerate()
                .map(|(i, p)| spot(p[0].into(), p[1].into(), sizes[i % 4], false))
                .collect::<Vec<_>>();
            let rects = placed(&spots);
            for (i, a) in rects.iter().enumerate() {
                assert!(rects[..i].iter().all(|b| !a.intersects(*b)), "{count}");
            }
        }
        let desk = |saved| {
            placed(&[
                spot(-700., 0., sizes[0], true),
                spot(600., 0., sizes[2], true),
                spot(640., 30., sizes[1], saved),
            ])
        };
        let rects = desk(true);
        assert!(rects[1].contains_rect(rects[2]));
        assert!(!rects[0].intersects(rects[1]));
        // By default it only came close by accident.
        let rects = desk(false);
        assert!(!rects[1].intersects(rects[2]));
    }

    #[test]
    fn neighbors_are_kept_apart_on_the_axis_with_more_room() {
        let wide = vec2(900., 300.);
        let spots = [spot(0., 0., wide, true), spot(200., 190., wide, true)];
        let by = spread(&spots);
        assert!(by.max_elem() < 1.8, "{by:?}");
        let rects = placed(&spots);
        assert!(!rects[0].intersects(rects[1]));
    }

    #[test]
    fn a_tiny_device_on_a_larger_one_can_be_reached() {
        let mat = Rect::from_center_size(pos2(200., 200.), vec2(300., 200.));
        let mouse = Rect::from_center_size(pos2(220., 210.), Vec2::splat(5.));
        let bodies = [mat, mouse];
        assert_eq!(in_front(&bodies, pos2(229., 218.)), Some(1));
        assert_eq!(in_front(&bodies, pos2(234., 218.)), Some(0));
        assert_eq!(in_front(&bodies, pos2(20., 20.)), None);
    }

    const KEYS: Output = Output::Product(619);
    const OTHER: Output = Output::Product(0x226);

    struct Rig {
        ctx: Context,
        e: Editor,
        zones: Zones,
        maps: Maps,
        frame: Rect,
    }
    impl Rig {
        fn new(devices: &[Output]) -> Self {
            let map = |d| StudioMap {
                id: layout::find(model(d), 1).map(|_| 1).or(Some(0)),
                frames: Ok(()),
                ports: None,
            };
            Self {
                ctx: Context::default(),
                e: Editor::default(),
                zones: devices
                    .iter()
                    .map(|&d| (d, vec![(5, "Backlight")]))
                    .collect(),
                maps: devices.iter().map(|&d| (d, map(d))).collect(),
                frame: Rect::NOTHING,
            }
        }
        fn draw(&mut self, events: Vec<Event>, m: Modifiers) -> FullOutput {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 1000.))),
                events: [Event::ModifiersChanged(m)]
                    .into_iter()
                    .chain(events)
                    .collect(),
                ..Default::default()
            };
            let (e, zones, maps) = (&mut self.e, &self.zones, &self.maps);
            let out =
                crate::ui::offscreen_frame(&self.ctx, input, |ui| e.draw(ui, zones, maps, None));
            for s in &out.shapes {
                if let Shape::Rect(r) = &s.shape
                    && r.fill == Color32::from_gray(11)
                    && r.rect.width() > 300.
                {
                    self.frame = r.rect;
                }
            }
            out
        }
        fn settle(&mut self) {
            self.draw(vec![], Modifiers::NONE);
            self.draw(vec![], Modifiers::NONE);
        }
        /// The W key of this drawing: its number and place on screen.
        fn w(&self, drawing: Drawing) -> (u16, Pos2) {
            let c = &self.e.canvas;
            let items = c.desk_items(&self.e.draft, &self.zones, &self.maps);
            let zoom = if c.zoom > 0. { c.zoom } else { c.fit };
            let origin = origin(self.frame, c.pan, extent(&items), zoom);
            let item = items.iter().find(|i| i.drawing == drawing).unwrap();
            let shape = item.shape.as_ref().unwrap();
            let view = item.view(shape, item.body(origin, zoom), zoom);
            let cells = display_cells(shape.board.layout, view);
            let (cell, r) = cells.iter().find(|(c, _)| c.key == Some(26)).unwrap();
            (cell.id, r.center())
        }
        fn drag(&mut self, from: Pos2, to: Pos2, m: Modifiers) {
            for mut event in crate::ui::test_input::drag(from, to, PointerButton::Primary) {
                if let Event::PointerButton { modifiers, .. } = &mut event {
                    *modifiers = m;
                }
                self.draw(vec![event], m);
            }
            self.draw(vec![], Modifiers::NONE);
        }
        fn click(&mut self, at: Pos2, m: Modifiers) {
            self.drag(at, at, m);
        }
        fn press(&mut self, name: &str) {
            let shown = self.draw(vec![], Modifiers::NONE);
            let at = shown.shapes.iter().find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == name => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            });
            let at = at.unwrap_or_else(|| panic!("missing {name}"));
            self.click(at, Modifiers::NONE);
        }
        fn chosen(&self) -> Option<(Output, Set)> {
            let picks = self.e.canvas.picks.as_ref()?;
            Some((picks.target, picks.cells.clone()))
        }
    }

    #[test]
    fn a_click_selects_one_light_on_a_turned_device_at_any_zoom() {
        let (keys, other) = (Drawing::primary(KEYS), Drawing::primary(OTHER));
        for turn in Orientation::ALL {
            let mut r = Rig::new(&[KEYS, OTHER]);
            r.e.draft.rotate(KEYS, turn);
            r.settle();
            for zoom in [0., 0.6] {
                r.e.canvas.zoom = zoom;
                r.settle();
                for (target, drawing) in [(KEYS, keys), (OTHER, other)] {
                    // Bring it into view.
                    r.e.canvas.pan += r.frame.center() - r.w(drawing).1;
                    r.settle();
                    let (id, at) = r.w(drawing);
                    assert!(r.frame.contains(at), "{turn:?} {zoom}");
                    r.click(at, Modifiers::NONE);
                    assert_eq!(r.chosen(), Some((target, [id].into())), "{turn:?} {zoom}");
                }
            }
        }
    }

    #[test]
    fn modifiers_keep_the_selection_on_its_device() {
        let (keys, other) = (Drawing::primary(KEYS), Drawing::primary(OTHER));
        let mut r = Rig::new(&[KEYS, OTHER]);
        r.settle();
        let (id, at) = r.w(keys);
        r.click(at, Modifiers::NONE);
        let first = Some((KEYS, Set::from([id])));
        assert_eq!(r.chosen(), first);
        r.click(r.w(other).1, Modifiers::ALT);
        assert_eq!(r.chosen(), first, "nothing to remove there");
        r.click(r.w(other).1, Modifiers::SHIFT);
        assert_eq!(r.chosen(), first, "nothing to add to there");
        // A box over both devices, begun beside them.
        let (from, to) = (r.frame.min + Vec2::splat(4.), r.frame.max - Vec2::splat(4.));
        r.drag(from, to, Modifiers::SHIFT);
        let (target, cells) = r.chosen().unwrap();
        assert_eq!(target, KEYS);
        assert!(cells.len() > 60 && cells.contains(&id));
        r.drag(from, to, Modifiers::ALT);
        assert_eq!(r.chosen(), None);
    }

    #[test]
    fn the_selection_stays_after_only_here() {
        let mut r = Rig::new(&[KEYS, OTHER]);
        r.settle();
        let (id, at) = r.w(Drawing::primary(OTHER));
        r.click(at, Modifiers::NONE);
        r.press("Only here");
        r.settle();
        let layer = &r.e.draft.layers[0];
        assert_eq!(layer.target, Some(OTHER));
        assert_eq!(layer.pixels.as_ref().unwrap().cells, Set::from([id]));
        assert_eq!(r.chosen(), Some((OTHER, [id].into())));
    }

    #[test]
    fn overlapping_devices_are_selected_from_the_front() {
        let mouse = Output::Product(0xaa);
        let mut r = Rig::new(&[KEYS, mouse]);
        r.e.draft.positions = [(KEYS, [0, 0]), (mouse, [60, 10])].into();
        r.settle();
        let middle = {
            let c = &r.e.canvas;
            let items = c.desk_items(&r.e.draft, &r.zones, &r.maps);
            let origin = origin(r.frame, c.pan, extent(&items), c.fit);
            let body = |t| {
                let item = items.iter().find(|i| i.drawing.target == t).unwrap();
                item.body(origin, c.fit)
            };
            assert!(body(KEYS).intersects(body(mouse)));
            body(mouse).center()
        };
        r.click(middle, Modifiers::NONE);
        assert_eq!(r.chosen().unwrap().0, mouse);
    }

    #[test]
    fn two_drawings_of_one_model_are_selected_apart() {
        let mut r = Rig::new(&[KEYS, OTHER]);
        let mut second = Layer::new(Kind::Static, r.e.draft.length);
        second.target = Some(KEYS);
        second.instance = Some(crate::studio::Instance {
            number: 2,
            ..Default::default()
        });
        r.e.draft.layers.push(second.clone());
        r.settle();
        let copy = Drawing::of(&second).unwrap();
        for (drawing, instance) in [(Drawing::primary(KEYS), None), (copy, second.instance)] {
            let (id, at) = r.w(drawing);
            r.click(at, Modifiers::NONE);
            let picks = r.e.canvas.picks.as_ref().unwrap();
            assert_eq!((picks.target, picks.cells.clone()), (KEYS, [id].into()));
            assert_eq!(picks.cover.instance, instance);
        }
    }

    #[test]
    fn a_controller_with_its_own_ports_keeps_single_lights_with_a_saved_selection() {
        let mut r = Rig::new(&[KEYS, OTHER]);
        let map = layout::find(619, 1).unwrap();
        let ports = Layout {
            cells: map
                .cells
                .iter()
                .map(|c| Cell {
                    leds: c.leds.clone(),
                    ..*c
                })
                .collect(),
            ..*map
        };
        r.maps.get_mut(&KEYS).unwrap().ports = Some(ports);
        let mut l = Layer::new(Kind::Static, r.e.draft.length);
        l.target = Some(KEYS);
        l.pixels = Some(Selection {
            layout: 1,
            cells: map.all(),
        });
        r.e.draft.layers.push(l);
        r.settle();
        let (id, at) = r.w(Drawing::primary(KEYS));
        r.click(at, Modifiers::NONE);
        assert_eq!(r.chosen(), Some((KEYS, [id].into())));
        let items = r.e.canvas.desk_items(&r.e.draft, &r.zones, &r.maps);
        let item = items.iter().find(|i| i.drawing.target == KEYS).unwrap();
        let own = r.maps[&KEYS].ports.as_ref().unwrap();
        assert!(std::ptr::eq(item.lights().unwrap().layout, own));
    }

    #[test]
    fn a_keyboard_with_an_unknown_layout_is_selected_as_a_whole() {
        let mut r = Rig::new(&[KEYS, OTHER]);
        let map = r.maps.get_mut(&KEYS).unwrap();
        map.id = None;
        map.frames = Err(FrameIssue::UnknownLayout);
        r.settle();
        let name = output_name(KEYS);
        r.press(name);
        assert_eq!(r.chosen(), Some((KEYS, Set::new())));
        let (_, at) = r.w(Drawing::primary(OTHER));
        r.click(at, Modifiers::ALT);
        assert_eq!(r.chosen(), Some((KEYS, Set::new())));
        r.press("Only here");
        let layer = &r.e.draft.layers[0];
        assert_eq!(layer.target, Some(KEYS));
        assert!(layer.pixels.is_none() && layer.mask.is_empty());
        assert!(!layer.selection_cleared());
    }

    #[test]
    fn a_double_click_opens_an_unknown_layout_only_with_a_drawing_to_show() {
        // Its editions differ, so without knowing which one nothing is drawn.
        let bare = Output::Product(0x0233);
        for (device, opens) in [(KEYS, true), (bare, false)] {
            let mut r = Rig::new(&[device, OTHER]);
            let map = r.maps.get_mut(&device).unwrap();
            map.id = None;
            map.frames = Err(FrameIssue::UnknownLayout);
            r.settle();
            r.press(output_name(device));
            assert!(!r.e.canvas.single_preview);
            r.press(output_name(device));
            assert_eq!(r.e.canvas.single_preview, opens, "{device:?}");
            if opens {
                assert_eq!(r.e.canvas.current, Some(device));
                r.settle();
                assert!(r.e.canvas.single_preview);
            }
        }
    }

    #[test]
    fn move_places_the_same_offline_devices_and_saves_only_a_real_move() {
        let mouse = Output::Product(0xaa);
        let mut r = Rig::new(&[]);
        for target in [KEYS, mouse] {
            let mut l = Layer::new(Kind::Wave, r.e.draft.length);
            l.target = Some(target);
            r.e.draft.layers.insert(0, l);
        }
        r.e.selected = 2;
        r.settle();
        let before = r.e.draft.clone();
        let items = r.e.canvas.desk_items(&r.e.draft, &r.zones, &r.maps);
        let shown = items.iter().map(|i| i.drawing.target).collect::<Vec<_>>();
        assert_eq!(shown.len(), 2);
        assert!(r.frame.is_positive(), "all devices are drawn");

        r.e.canvas.tool = Tool::Move;
        r.settle();
        let place = |r: &Rig, d: Output| {
            r.ctx
                .data(|m| m.get_temp::<Rect>(Id::new(("device-rect", d))))
        };
        for target in shown {
            assert!(place(&r, target).is_some(), "{target:?}");
        }
        assert!(r.e.draft == before, "looking saves nothing");

        let origins = r.e.canvas.origins(&before, &r.zones);
        let at = place(&r, mouse).unwrap().center();
        r.drag(at, at + vec2(30., 20.), Modifiers::ALT);
        let saved = &r.e.draft.positions;
        assert_eq!(saved.keys().collect::<Vec<_>>(), [&mouse, &KEYS]);
        assert_ne!(saved[&mouse], origins[&mouse]);
        // The first move also keeps the others where they were.
        assert_eq!(saved[&KEYS], origins[&KEYS]);
        assert!(r.e.draft.extents.is_empty());
        assert!(r.e.draft.layers == before.layers);
    }

    #[test]
    fn all_devices_have_dark_keys_and_show_the_one_under_the_pointer() {
        let mat = Output::Product(0xc00);
        let mut r = Rig::new(&[KEYS, mat]);
        r.settle();
        let fills = |r: &Rig, f: &FullOutput, gray: u8| {
            let count = f.shapes.iter().filter(|s| match &s.shape {
                Shape::Rect(shape) => {
                    shape.fill == Color32::from_gray(gray) && r.frame.intersects(shape.rect)
                }
                _ => false,
            });
            count.count()
        };
        // This mat has no outline to fill.
        let middle = {
            let c = &r.e.canvas;
            let items = c.desk_items(&r.e.draft, &r.zones, &r.maps);
            let origin = origin(r.frame, c.pan, extent(&items), c.fit);
            let item = items.iter().find(|i| i.drawing.target == mat).unwrap();
            item.body(origin, c.fit).center()
        };
        r.draw(vec![Event::PointerMoved(middle)], Modifiers::NONE);
        let shown = r.draw(vec![], Modifiers::NONE);
        assert_eq!(fills(&r, &shown, 34), 1);
        assert_eq!(fills(&r, &shown, 20), 0, "nothing hides it");
        r.e.canvas.zoom = 1.;
        r.settle();
        r.e.canvas.pan += r.frame.center() - r.w(Drawing::primary(KEYS)).1;
        let shown = r.draw(vec![], Modifiers::NONE);
        assert!(fills(&r, &shown, 15) > 20);
    }
}

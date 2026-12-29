//! Interactions are anchored to fixed row rectangles. The controls that
//! appear over a row must never determine whether that row is hovered.
use super::*;
use events::{Pairs, mouse_delta};

use phases::ROW;
const RED: Color32 = Color32::from_rgb(200, 50, 60);
const CHECKED: Color32 = Color32::from_rgb(27, 56, 22);

pub(super) fn grip(ui: &Ui, c: Pos2, color: Color32) {
    for y in [-9., -3., 3., 9.] {
        for x in [-3., 3.] {
            ui.painter().circle_filled(c + vec2(x, y), 1.65, color);
        }
    }
}
pub(super) fn trash(ui: &mut Ui, c: Pos2, id: impl std::hash::Hash + std::fmt::Debug) -> bool {
    let r = hit(ui, Rect::from_center_size(c, vec2(27., 31.)), id);
    let fill = if r.hovered() { RED } else { INK };
    let p = ui.painter();
    p.rect_filled(rect(c, -6., -4., 12., 14.), 1, fill);
    p.rect_filled(rect(c, -8., -8., 16., 2.5), 1, fill);
    p.rect_filled(rect(c, -3., -10., 6., 3.), 1, fill);
    r.on_hover_text(tr("Delete")).clicked()
}
fn duplicate(ui: &mut Ui, c: Pos2, i: usize, base: Color32) -> bool {
    let r = hit(ui, Rect::from_center_size(c, vec2(27., 31.)), ("copy", i));
    let fill = if r.hovered() { GREEN } else { INK };
    let p = ui.painter();
    p.rect_stroke(
        rect(c, -3., -9., 12., 12.),
        2,
        Stroke::new(2., fill),
        StrokeKind::Inside,
    );
    let front = rect(c, -9., -4., 13., 13.);
    p.rect_filled(front.expand(1.), 2, base);
    p.rect_filled(front, 2, fill);
    r.on_hover_text(tr("Duplicate")).clicked()
}
fn arrow(ui: &Ui, c: Pos2, down: bool) {
    let d = if down { 1. } else { -1. };
    let p = ui.painter();
    p.rect_filled(rect(c, -6., 5., 12., 2.), 1, INK);
    p.rect_filled(
        Rect::from_center_size(c - vec2(0., 1.5 + 2. * d), vec2(2., 6.)),
        1,
        INK,
    );
    p.add(Shape::convex_polygon(
        vec![
            c + vec2(-4., -1.5),
            c + vec2(4., -1.5),
            c + vec2(0., -1.5 + 4. * d),
        ],
        INK,
        Stroke::NONE,
    ));
}
/// Clip before generating the dashes so even a 100,000-row span is cheap.
fn link(ui: &Ui, x: f32, top: f32, bottom: f32) {
    let clip = ui.clip_rect();
    let mut y = top + ((clip.top() - top) / 7.).floor().max(0.) * 7.;
    while y < bottom.min(clip.bottom()) {
        ui.painter().rect_filled(
            Rect::from_x_y_ranges(x - 1. ..=x + 1., y..=(y + 5.).min(bottom)),
            0,
            GREEN,
        );
        y += 7.;
    }
    for y in [top, bottom] {
        ui.painter().circle_filled(pos2(x, y), 3., GREEN);
    }
}
fn short(s: &str, empty: &str) -> String {
    if s.is_empty() {
        return empty.into();
    }
    let mut v: String = s.chars().take(42).collect();
    if v.len() < s.len() {
        v.push('…');
    }
    v.replace(['\r', '\n'], " ")
}
fn details(steps: &[Step], i: usize, pairs: &Pairs) -> (&'static str, Option<bool>, String) {
    use Step::*;
    let step = &steps[i];
    match step {
        Down(k) | Up(k) => (
            "keys",
            Some(matches!(step, Down(_))),
            if *k == 0 {
                tr("No key set").into()
            } else {
                key_name(*k).into()
            },
        ),
        UnassignedMouse(d) => ("buttons", Some(*d), tr("Select an action").into()),
        Buttons(_) | MouseEdge(..) => {
            if let Some((bit, d)) = mouse_delta(steps, i) {
                ("buttons", Some(d), tr(properties::button_name(bit)).into())
            } else {
                ("buttons", None, notice(step.label()))
            }
        }
        DoubleClick(d) => ("buttons", Some(*d), tr("Double Click").into()),
        HorizontalWheel(right) => (
            "buttons",
            None,
            if *right {
                tr("Scroll Right")
            } else {
                tr("Scroll Left")
            }
            .into(),
        ),
        RandomDelay(a, b) => (
            "delay",
            None,
            format!("{:.3} – {:.3}s", *a as f64 / 1000., *b as f64 / 1000.),
        ),
        Wheel(up) => (
            "buttons",
            None,
            if *up {
                tr("Scroll Up")
            } else {
                tr("Scroll Down")
            }
            .into(),
        ),
        Path(_) | Cursor(..) | MouseDelta(..) | Offset(..) | Foreground(..) => {
            ("cursor", None, notice(step.label()))
        }
        Part(_) => ("macro", None, crate::i18n::uppercase(&notice(step.label()))),
        Delay(n) => ("delay", None, format!("{}s", *n as f64 / 1000.)),
        LoopStart(n) => ("loop", None, trf!("Start Loop     × {0}", n)),
        LoopEnd => ("loop", None, tr("End Loop").into()),
        Text(s) => ("text", None, trf!("Text:  {0}", short(s, tr("Enter Text")))),
        Launch { target, .. } => ("launch", None, short(target, tr("Program or Website"))),
        RunCommand(s) => (
            "command",
            None,
            trf!("Run Command:  {0}", short(s, tr("Enter command"))),
        ),
        Macro(s) => (
            "insert-macro",
            None,
            trf!("Macro:  {0}", short(s, tr("Select a Macro"))),
        ),
        LegacyMacro(s) => (
            "insert-macro",
            None,
            trf!("Relink:  {0}", short(s, tr("Select a Macro"))),
        ),
        Switch(s) => (
            if s.lighting() { "scene" } else { "layers" },
            None,
            notice(s.label()),
        ),
        Audio(action) => ("media", None, tr(action.name()).into()),
        Media(v) => {
            let id = if *v == 0 {
                pairs.other[i]
                    .and_then(|j| {
                        if let Media(id) = steps[j] {
                            Some(id)
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0)
            } else {
                *v
            };
            (
                "media",
                Some(*v != 0),
                trf!("Multimedia:  {0}", tr(label(MEDIA, id))),
            )
        }
    }
}

enum Action {
    Phase(phases::Op),
    Value(usize, Step, u8),
    Toggle(usize, bool),
    Edit(usize),
    Selection(SelectionCommand),
    Button(usize, RowAction),
    Drop(Drag, usize),
    Clear,
}

impl App {
    fn row_menu(&mut self, response: &Response, row: Option<usize>) -> Option<Action> {
        use SelectionCommand::*;
        if response.secondary_clicked() {
            // Right-click inside a selection operates on the whole selection.
            // Elsewhere, target just that row or the empty insertion area.
            if let Some(i) = row {
                if !self.editor.selected(i) {
                    self.editor.show_phase(&self.seq.steps, i);
                    self.editor.focus_event(i);
                }
            } else {
                self.editor.clear_selection();
            }
        }
        let mut action = None;
        response.context_menu(|ui| {
            let (n, total) = self.editor.action_counts(&self.seq.steps);
            if let Some(i) = row
                && n == 1
                && ui.button(tr("Edit")).clicked()
            {
                action = Some(Action::Edit(i));
                ui.close();
            }
            for (label, command, key) in [
                (tr("Cut"), Cut, Key::X),
                (tr("Copy"), Copy, Key::C),
                (tr("Paste"), Paste, Key::V),
                (tr("Duplicate"), Duplicate, Key::D),
                (tr("Delete"), Delete, Key::Delete),
                (tr("Select all"), SelectAll, Key::A),
            ] {
                let enabled = match command {
                    Paste => !self.editor.clipboard.is_empty(),
                    SelectAll => total > 0,
                    _ if n == 0 => continue,
                    _ => true,
                };
                let mods = if command == Delete {
                    Modifiers::NONE
                } else {
                    Modifiers::COMMAND
                };
                let hint = ui.ctx().format_shortcut(&KeyboardShortcut::new(mods, key));
                if ui
                    .add_enabled(enabled, Button::new(label).shortcut_text(hint))
                    .clicked()
                {
                    action = Some(Action::Selection(command));
                    ui.close();
                }
            }
        });
        action
    }

    pub(super) fn event_symbol(&self, ui: &Ui, icon: &str, c: Pos2) {
        if icon == "scene" {
            for i in 0..6 {
                let a = std::f32::consts::TAU * (i as f32) / 6.;
                let color = Color32::from(eframe::egui::ecolor::Hsva::new(
                    i as f32 / 6.,
                    0.85,
                    0.96,
                    1.,
                ));
                ui.painter()
                    .circle_filled(c + vec2(a.cos(), a.sin()) * 6.2, 3.3, color);
            }
            return;
        }
        if !matches!(icon, "launch" | "command") {
            self.artwork.symbol(ui, icon, c, 20.);
            return;
        }
        let launch = icon == "launch";
        let color = if launch {
            Color32::from_rgb(226, 36, 125)
        } else {
            Color32::from_rgb(22, 170, 216)
        };
        Self::program_symbol(ui.painter(), c, launch, color);
    }

    fn program_symbol(p: &Painter, c: Pos2, launch: bool, color: Color32) {
        let stroke = Stroke::new(1.8, color);
        let path = |points: &[(f32, f32)]| {
            p.add(Shape::line(
                points.iter().map(|&(x, y)| c + vec2(x, y)).collect(),
                stroke,
            ));
        };
        if launch {
            path(&[(8., 0.), (8., 6.), (-8., 6.), (-8., -5.), (1., -5.)]);
            path(&[(2., -7.), (9., -7.), (9., -1.)]);
            path(&[(2., 0.), (9., -7.)]);
        } else {
            p.rect_stroke(rect(c, -9., -7., 18., 14.), 1, stroke, StrokeKind::Inside);
            path(&[(-6., -2.), (-3., 1.), (-6., 4.)]);
            path(&[(-1., 3.), (5., 3.)]);
        }
    }
    // Paint above the panels and scrollbar. The preview never receives input.
    fn drag_preview(&self, ui: &Ui, point: Pos2, drag: Drag, allowed: bool, pairs: &Pairs) {
        let (icon, label) = match drag {
            Drag::Row { index, .. } => {
                let n = if self.editor.selected(index) {
                    self.editor.action_counts(&self.seq.steps).0
                } else {
                    1
                };
                let icon = if n > 1 {
                    "layers"
                } else {
                    details(&self.seq.steps, index, pairs).0
                };
                (icon, trf!("Move {0} action(s)", n))
            }
            Drag::Tool(tool) => {
                let Some((_, name, icon)) = Tool::ALL.iter().find(|(kind, ..)| *kind == tool)
                else {
                    return;
                };
                (*icon, tr(name).into())
            }
        };
        let ctx = ui.ctx();
        let painter =
            ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("macro-drag-preview")));
        let screen = ctx.content_rect();
        let width = 280.;
        let x = if point.x + width + 12. > screen.right() {
            point.x - width - 12.
        } else {
            point.x + 12.
        };
        let badge = Rect::from_min_size(
            pos2(
                x.max(screen.left()),
                (point.y - 10.).min(screen.bottom() - 40.).max(screen.top()),
            ),
            vec2(width, 40.),
        );
        painter.rect_filled(badge, 5, if allowed { GREEN } else { RED });
        let ink = Color32::from_gray(33);
        let center = badge.left_center() + vec2(30., 0.);
        if matches!(icon, "launch" | "command") {
            Self::program_symbol(&painter, center, icon == "launch", ink);
        } else if icon == "scene" {
            painter.circle_stroke(center, 4., Stroke::new(2., ink));
            for i in 0..8 {
                let a = Vec2::angled(std::f32::consts::TAU * i as f32 / 8.);
                painter.line_segment([center + a * 7., center + a * 10.], Stroke::new(1.8, ink));
            }
        } else if icon == "delay" {
            painter.circle_stroke(center, 9., Stroke::new(2., ink));
            painter.add(Shape::line(
                vec![center - vec2(0., 6.), center, center + vec2(5., 0.)],
                Stroke::new(2., ink),
            ));
        } else {
            self.artwork.paint_icon(
                &painter,
                icon,
                Rect::from_center_size(center, Vec2::splat(20.)),
                ink,
            );
        }
        let mut job =
            eframe::egui::text::LayoutJob::simple_singleline(label, FontId::proportional(14.), ink);
        job.sections[0].format.extra_letter_spacing = 0.35;
        let galley = painter.layout_job(job);
        let pos = badge.left_center() + vec2(50., -galley.size().y / 2.);
        painter.galley(pos, galley.clone(), ink);
        painter.galley(pos + vec2(1. / ctx.pixels_per_point(), 0.), galley, ink);
    }

    pub(super) fn event_list(&mut self, ui: &mut Ui, b: Rect) {
        let count = self.seq.steps.len();
        let pairs = Pairs::new(&self.seq.steps);
        let mut sub = child(ui, b, "events");
        sub.spacing_mut().item_spacing.y = 0.;
        let mut action = None;
        let (pos, up, down, shift, cancel) = ui.input(|s| {
            (
                s.pointer.interact_pos(),
                s.pointer.primary_released(),
                s.pointer.primary_down(),
                s.modifiers.shift,
                !s.focused || s.key_pressed(Key::Escape),
            )
        });
        if !ui.input(|s| s.focused) || cancel && self.editor.capture_key {
            self.editor.drag = None;
            self.editor.capture_key = false;
            self.editor.inline = None;
        }
        if cancel
            || (!down && !up)
            || matches!(self.editor.drag,Some(Drag::Row{index,..}) if index>=count)
        {
            self.editor.drag = None;
        }
        let rows = phases::Rows::new(&self.seq.steps, self.editor.phase);
        let menus = self.can_edit_rows(ui) && self.editor.drag.is_none();
        let open = Popup::is_any_open(ui.ctx());
        let mut scroll = ScrollArea::vertical()
            .id_salt("timeline-rows")
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.editor.reveal) {
            let i = self.editor.row.unwrap_or_else(|| count.saturating_sub(1));
            let y = rows.top(i);
            scroll = scroll.vertical_scroll_offset((y - b.height() * 0.65).max(0.));
        }
        scroll.show_viewport(&mut sub, |ui, viewport| {
            ui.set_height(rows.size());
            let range = rows.visible(viewport);
            if self.editor.inline.is_some_and(|i| !range.contains(&i)) {
                self.editor.inline = None;
                self.editor.capture_key = false;
            }
            let top = ui.max_rect().top();
            let width = ui.available_width();
            let left = ui.max_rect().left();
            let mut hovered = None;
            let mut grip_hover = false;
            let mut grip_pressed = false;
            for i in range {
                let y = top + rows.top(i);
                if let Some(phase) = rows.header(i) {
                    let r = Rect::from_min_max(
                        pos2(left, y),
                        pos2(left + width, top + rows.top(i + 1)),
                    );
                    if let Some(op) = rows.paint_header(ui, r, phase, self.editor.phase.active) {
                        action = Some(Action::Phase(op));
                    }
                    continue;
                }
                let r = Rect::from_min_size(pos2(left, y), vec2(width, ROW));
                let c = r.left_center();
                let active = self.editor.selected(i);
                let partner = pairs.other[i].is_some_and(|j| self.editor.selected(j));
                let hot = self.editor.drag.is_none() && ui.rect_contains_pointer(r);
                let origin = matches!(self.editor.drag,Some(Drag::Row{index,..}) if index==i);
                let base = if active || partner { CHECKED } else { PANEL };
                ui.painter().rect_filled(r, 0, base);
                line(ui, r.left_top(), r.right_top(), BG);
                if hot {
                    hovered = Some(i);
                }
                if hot || origin {
                    border(ui, r, 0, GREEN);
                }
                let response = ui.interact(r, ui.id().with(("event", i)), Sense::click_and_drag());
                let grip_rect = Rect::from_center_size(c + vec2(width - 20., 0.), vec2(18., 28.));
                let handle = ui.interact(
                    grip_rect,
                    ui.id().with(("grip", i)),
                    Sense::click_and_drag(),
                );
                grip_hover |= hot && handle.hovered() && pos.is_some_and(|p| grip_rect.contains(p));
                grip_pressed |= down && handle.is_pointer_button_down_on();
                let from_grip = handle.drag_started_by(PointerButton::Primary);
                if !cancel && (from_grip || response.drag_started_by(PointerButton::Primary)) {
                    self.editor.drag = Some(Drag::Row {
                        index: i,
                        from_grip,
                    });
                }
                if menus
                    && (open || response.secondary_clicked() || handle.secondary_clicked())
                    && let Some(op) = self.row_menu(&response.union(handle.clone()), Some(i))
                {
                    action = Some(op);
                }
                if hot || active || origin {
                    let check = rect(c, 10., -10., 20., 20.);
                    border(
                        ui,
                        check,
                        2,
                        if active {
                            GREEN
                        } else {
                            Color32::from_gray(112)
                        },
                    );
                    if active {
                        ui.painter().add(Shape::line(
                            vec![c + vec2(14., 0.), c + vec2(19., 5.), c + vec2(26., -5.)],
                            Stroke::new(2., GREEN),
                        ));
                    }
                }
                let (icon, dir, title) = details(&self.seq.steps, i, &pairs);
                let dir = dir.filter(|_| rows.commands.is_none());
                let indent = pairs.depth[i].min(6) as f32 * 11.;
                self.event_symbol(ui, icon, c + vec2(60. + indent, 0.));
                if let Some(down) = dir {
                    arrow(ui, c + vec2(90. + indent, 0.), down);
                }
                let at = c + vec2(if dir.is_some() { 110. } else { 80. } + indent, 0.);
                if hot
                    && !down
                    && let Step::Path(path) = &self.seq.steps[i]
                {
                    motion::hover(ui, response.id.with("movement"), r, at, path);
                }
                let clip = rect(at, 0., -19., (r.right() - at.x - 112.).max(1.), 38.)
                    .intersect(ui.clip_rect());
                let ink = if hot { GREEN } else { INK };
                let name = input_line(ui, &title, 14., (r.right() - at.x - 114.).max(1.), ink);
                let title_rect = Align2::LEFT_CENTER.anchor_size(at, name.size());
                if name.elided {
                    response.clone().on_hover_text(title);
                }
                ui.painter()
                    .with_clip_rect(clip)
                    .galley(title_rect.min, name, ink);
                let label_rect = title_rect.expand(4.).intersect(clip);
                if hot && ui.rect_contains_pointer(label_rect) {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if response.clicked() || handle.clicked() {
                    let value = pos.is_some_and(|p| label_rect.contains(p));
                    action = Some(
                        if !shift
                            && (value
                                || matches!(self.seq.steps[i], Step::LoopStart(_) | Step::LoopEnd)
                                    && pos.is_some_and(|p| p.x > c.x + 32.))
                        {
                            Action::Edit(i)
                        } else {
                            Action::Toggle(i, shift)
                        },
                    );
                }
                if hot || origin {
                    grip(
                        ui,
                        c + vec2(width - 20., 0.),
                        if handle.hovered() && !origin {
                            GREEN
                        } else {
                            EDGE
                        },
                    );
                }
                // Register controls on every frame, including the first frame
                // after the pointer enters the row.
                let mut controls = child(ui, r, ("controls", i));
                if !hot && !origin {
                    controls.set_opacity(0.);
                }
                if duplicate(&mut controls, c + vec2(width - 92., 0.), i, base) {
                    action = Some(Action::Button(i, RowAction::Duplicate));
                }
                if trash(&mut controls, c + vec2(width - 56., 0.), ("remove", i)) {
                    action = Some(Action::Button(i, RowAction::Delete));
                }
                if self.editor.inline == Some(i)
                    && let Some((step, mods)) = self.inline_value(ui, i, at, &pairs)
                {
                    action = Some(Action::Value(i, step, mods));
                }
            }
            let bottom = top + rows.size();
            if bottom < b.bottom() && (count > 0 || !self.editor.clipboard.is_empty()) {
                let empty = ui.interact(
                    b.with_min_y(bottom).with_max_x(left + width),
                    ui.id().with("timeline-empty"),
                    Sense::click(),
                );
                if menus
                    && (open || empty.secondary_clicked())
                    && let Some(op) = self.row_menu(&empty, None)
                {
                    action = Some(op);
                }
            }
            if self.editor.drag.is_none()
                && rows.commands.is_none()
                && let Some(i) = hovered
                && let Some(range) = pairs.block(i)
            {
                link(
                    ui,
                    left + 40.,
                    top + rows.top(range.start) + ROW / 2.,
                    top + rows.top(range.end - 1) + ROW / 2.,
                );
            }
            let grabbed = matches!(
                self.editor.drag,
                Some(Drag::Row {
                    from_grip: true,
                    ..
                })
            );
            if !cancel && down && (grabbed || grip_pressed) {
                hand::show(ui.ctx(), true);
            } else if !down && grip_hover {
                hand::show(ui.ctx(), false);
            }
            if let (Some(drag), Some(point)) = (self.editor.drag, pos) {
                let over = b.with_min_y(b.top() - 54.).contains(point);
                let mut allowed = false;
                if over {
                    // The header is the first gap. A row accepts a drop at
                    // its bottom edge. Use the exact same gap on release.
                    // Keep the separator itself in the gap being drawn.
                    let at = if point.y < b.top() {
                        rows.gap(0.)
                    } else if point.y > top + rows.size() && matches!(drag, Drag::Tool(_)) {
                        self.editor.take_gap(&self.seq.steps)
                    } else {
                        rows.gap(point.y - top)
                    };
                    let steps_before_gap = at.checked_sub(1).map(|prev| match &rows.commands {
                        Some(c) if c.len() > 0 => c.leader(c.number(prev)),
                        _ => prev,
                    });
                    let mut on_source = false;
                    allowed = match drag {
                        Drag::Tool(_) => true,
                        Drag::Row { index, .. } => {
                            let rows = self.editor.drag_rows(index, &self.seq.steps);
                            on_source = steps_before_gap.is_some_and(|i| rows.contains(&i));
                            !on_source
                                && events::move_order(&self.seq.steps, &rows, at, &pairs).is_some()
                        }
                    };
                    if up && allowed {
                        action = Some(Action::Drop(drag, at));
                    }
                    if down && !on_source {
                        let y = (top + rows.top(at))
                            .max(b.top() + 0.5)
                            .min(b.bottom() - 0.5);
                        ui.painter().line_segment(
                            [pos2(left, y), pos2(left + width, y)],
                            Stroke::new(1., if allowed { GREEN } else { RED }),
                        );
                    }
                    if down && b.contains(point) {
                        let dy = if point.y < b.top() + 20. {
                            9.
                        } else if point.y > b.bottom() - 20. {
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
                if down {
                    self.drag_preview(ui, point, drag, allowed, &pairs);
                }
            } else if up
                && action.is_none()
                && hovered.is_none()
                && ui.rect_contains_pointer(b)
                && pos.is_some_and(|p| p.y > top + rows.size())
                && ui.input(|i| i.pointer.any_click())
            {
                action = Some(Action::Clear);
            }
        });
        if up || !down {
            self.editor.drag = None;
        }
        if let Some(action) = action {
            match action {
                Action::Phase(op) => {
                    if self.editor.phase_op(&mut self.seq, op) {
                        self.begin_take(ui);
                    }
                }
                Action::Clear => self.editor.clear_selection(),
                Action::Selection(command) => self.selection_command(command),
                Action::Toggle(i, extend) => {
                    if self.editor.all {
                        self.editor.set_range(0..count);
                    }
                    self.editor.show_phase(&self.seq.steps, i);
                    self.editor.click_row(i, extend, count);
                    if !extend && (rows.headers().is_some() || rows.commands.is_some()) {
                        let actions = self.editor.action_indices(&self.seq.steps);
                        self.editor.select_rows(actions);
                    }
                }
                Action::Edit(i) => {
                    self.editor.show_phase(&self.seq.steps, i);
                    self.begin_edit(i);
                }
                Action::Value(i, step, mods) => {
                    let before = self.seq.clone();
                    if mods != 0
                        && let Step::Down(key) = step
                    {
                        let held = (0..8)
                            .filter(|&n| mods & (1 << n) != 0)
                            .map(|n| 224 + n)
                            .collect::<Vec<_>>();
                        self.key_combo(i, key, &held);
                    } else {
                        self.replace_event(i, step);
                    }
                    if before != self.seq {
                        self.editor.remember(before);
                    }
                }
                Action::Button(i, op) => {
                    let before = self.seq.clone();
                    self.editor.focus_event(i);
                    self.editor.row_action(&mut self.seq.steps, op);
                    if before != self.seq {
                        self.editor.remember(before);
                    }
                }
                Action::Drop(Drag::Tool(tool), at) => self.add_tool(tool, at),
                Action::Drop(Drag::Row { index: i, .. }, at) => {
                    let rows = self.editor.drag_rows(i, &self.seq.steps);
                    let before = self.seq.clone();
                    self.editor.move_to(&mut self.seq.steps, rows, at, &pairs);
                    if before != self.seq {
                        self.editor.remember(before);
                    }
                }
            }
            ui.ctx().request_repaint();
        }
    }
}

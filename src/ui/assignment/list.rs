//! Synapse's compact side panel offers both the physical input list and
//! a customized-only view. Use the same labels as the canvas, including
//! local macros, linked actions, and both layers of replaceable plates.
use super::*;

#[derive(Default)]
pub(in crate::ui) struct List {
    pid: Option<u16>,
    custom: bool,
    query: String,
    hover: Option<usize>,
}
pub(in crate::ui) struct Row {
    pub key: usize,
    pub view: String,
    pub input: String,
    pub output: String,
    pub category: String,
    pub custom: bool,
}
impl Row {
    fn visible(&self, custom: bool, search: &str) -> bool {
        (!custom || self.custom)
            && (search.is_empty()
                || [&self.input, &self.output, &self.category, &self.view]
                    .iter()
                    .any(|s| s.to_lowercase().contains(search))
                || tr(&self.category).to_lowercase().contains(search))
    }
}
pub(super) const WIDTH: f32 = 230.;
impl List {
    pub(super) fn editor_left(&self, pid: u16, bounds: Rect) -> f32 {
        if self.open(pid) && bounds.width() >= 1232. {
            WIDTH + 6.
        } else {
            (workspace_rect(bounds).left() - bounds.left() + 18.).min(200.)
        }
    }
    pub(in crate::ui) fn content_inset(&self, pid: u16, bounds: Rect, editing: bool) -> f32 {
        if editing {
            self.editor_left(pid, bounds) + 302.
        } else if self.open(pid) {
            WIDTH + 8.
        } else {
            0.
        }
    }
    pub(in crate::ui) fn close(&mut self) {
        *self = Self::default();
    }
    pub(in crate::ui) fn open(&self, pid: u16) -> bool {
        self.pid == Some(pid)
    }
    pub(in crate::ui) fn highlights(&self, pid: u16, key: usize) -> bool {
        self.open(pid) && self.hover == Some(key)
    }
    pub(in crate::ui) fn control(&mut self, ui: &mut Ui, pid: u16, b: Rect) {
        let response = hit(ui, b, ("button-panel", pid));
        let color = if self.open(pid) || response.hovered() {
            GREEN
        } else {
            INK
        };
        ui.painter().rect_filled(b, 14, PANEL);
        border(ui, b, 14, if self.open(pid) { GREEN } else { EDGE });
        let inner = b.shrink2(vec2(11., 7.));
        border(ui, inner, 1, color);
        ui.painter().rect_filled(
            Rect::from_min_size(inner.min, vec2(5., inner.height())),
            1,
            color,
        );
        if response
            .on_hover_text(if self.open(pid) {
                tr("Hide button list")
            } else {
                tr("Show all buttons or only customized assignments")
            })
            .clicked()
        {
            let open = self.open(pid);
            self.close();
            if !open {
                self.pid = Some(pid);
            }
        }
    }
    pub(in crate::ui) fn show(
        &mut self,
        ctx: &Context,
        pid: u16,
        editing: bool,
        selected: Option<usize>,
        rows: &[Row],
        can_read: Option<bool>,
    ) -> (Option<usize>, bool) {
        self.hover = None;
        if !self.open(pid) {
            return (None, false);
        }
        if editing && ctx.content_rect().width() < 1232. {
            return (None, false);
        }
        let at = ctx.content_rect().min + vec2(0., 126.);
        let mut close = !editing
            && !ctx.egui_wants_keyboard_input()
            && !Popup::is_any_open(ctx)
            && ctx.input(|i| i.key_pressed(Key::Escape));
        let mut picked = None;
        let mut reload = false;
        let h = (ctx.content_rect().height() - 126.).max(270.);
        let search = if self.custom {
            tr("Customized")
        } else {
            tr("All Buttons")
        };
        Area::new(Id::new(("customize-list", pid)))
            .order(Order::Middle)
            .movable(false)
            .fixed_pos(at)
            .show(ctx, |ui| {
                let (b, _) = ui.allocate_exact_size(vec2(WIDTH, h), Sense::hover());
                ui.painter().rect_filled(b, 0, Color32::from_gray(45));
                let o = b.min;
                let mut header = child(ui, rect(o, 10., 8., WIDTH - 48., 64.), "button-list-top");
                ComboBox::from_id_salt("filter")
                    .width(WIDTH - 50.)
                    .selected_text(search)
                    .show_ui(&mut header, |ui| {
                        ui.selectable_value(&mut self.custom, false, tr("All Buttons"));
                        ui.selectable_value(&mut self.custom, true, tr("Customized"));
                    });
                let cross = rect(o, WIDTH - 34., 7., 30., 32.);
                text(ui, cross.center(), Align2::CENTER_CENTER, "×", 23., INK);
                close |= hit(ui, cross, "close-list")
                    .on_hover_text(tr("Close"))
                    .clicked();
                ui.put(
                    rect(o, 10., 44., WIDTH - 20., 25.),
                    TextEdit::singleline(&mut self.query)
                        .hint_text(tr("Search buttons or assignments"))
                        .char_limit(128),
                );
                let q = self.query.trim().to_lowercase();
                let footer = if can_read.is_some() { 47. } else { 7. };
                let mut body = child(ui, rect(o, 1., 78., WIDTH - 2., h - 78. - footer), "list");
                body.spacing_mut().item_spacing.y = 0.;
                ScrollArea::vertical()
                    .id_salt(("panel-bindings", self.custom, &q))
                    .auto_shrink([false, false])
                    .show(&mut body, |ui| {
                        let mut view = None;
                        for row in rows.iter().filter(|r| r.visible(self.custom, &q)) {
                            if view != Some(&row.view) {
                                view = Some(&row.view);
                                if !row.view.is_empty() {
                                    let (b, _) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), 26.),
                                        Sense::hover(),
                                    );
                                    ui.painter().rect_filled(b, 0, BG);
                                    let g = input_line(ui, &row.view, 12., b.width() - 24., INK);
                                    ui.painter().galley(b.min + vec2(12., 5.), g, INK);
                                }
                            }
                            let (b, r) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 50.),
                                Sense::click(),
                            );
                            if r.hovered() {
                                self.hover = Some(row.key);
                            }
                            let active = selected == Some(row.key);
                            if active || r.hovered() {
                                ui.painter()
                                    .rect_filled(b, 0, if active { SELECTED } else { BG });
                            }
                            if active {
                                ui.painter().rect_filled(
                                    Rect::from_min_size(b.min, vec2(2., b.height())),
                                    0,
                                    GREEN,
                                );
                            }
                            let w = 67.;
                            line(
                                ui,
                                b.min + vec2(w - 7., 8.),
                                b.left_bottom() + vec2(w - 7., -8.),
                                EDGE,
                            );
                            let tag = input_line(ui, &row.input, 12., w - 13., INK);
                            let description = input_line(
                                ui,
                                &crate::i18n::uppercase(tr(&row.category)),
                                10.,
                                b.width() - w - 8.,
                                SOFT,
                            );
                            let color = if row.custom || r.hovered() {
                                GREEN
                            } else {
                                INK
                            };
                            let output =
                                input_line(ui, &row.output, 14., b.width() - w - 8., color);
                            let pos = b.min + vec2(8., (b.height() - tag.size().y) / 2.);
                            ui.painter().galley(pos, tag, INK);
                            ui.painter().galley(b.min + vec2(w, 6.), description, SOFT);
                            ui.painter().galley(b.min + vec2(w, 21.), output, color);
                            ui.painter().line_segment(
                                [b.left_bottom(), b.right_bottom()],
                                Stroke::new(1., BG),
                            );
                            if r.on_hover_text(format!(
                                "{} · {}\n{}",
                                row.input,
                                tr(&row.category),
                                row.output
                            ))
                            .clicked()
                            {
                                picked = Some(row.key);
                            }
                        }
                        if view.is_none() {
                            ui.add_space(13.);
                            ui.vertical_centered(|ui| {
                                caption(
                                    ui,
                                    if !q.is_empty() {
                                        tr("No matching buttons")
                                    } else if self.custom {
                                        tr("No customized buttons")
                                    } else {
                                        tr("No editable buttons in this layer")
                                    },
                                );
                            });
                        }
                    });
                if let Some(enabled) = can_read {
                    let mut footer =
                        child(ui, rect(o, 10., h - 39., WIDTH - 20., 35.), "list-read");
                    reload = footer
                        .add_enabled(enabled, Button::new(tr("Read assignments")))
                        .on_hover_text(tr("Read both layers from the mouse"))
                        .clicked();
                }
            });
        if close {
            self.close();
        }
        (picked, reload)
    }
}

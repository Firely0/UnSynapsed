//! Layer controls and a draggable, time-scaled preview. Playing the timeline
//! in the editor only repaints the swatches. Live output is an explicit action.
use super::*;
mod art;
mod canvas;
mod colors;
pub(super) const MAX_SWATCHES: usize = colors::MAX_SWATCHES;

/// The draft owns edits and undo history. Saved swatches and a live
/// screen preview each have their own lifetime, outside of the timeline.
struct Palette<'a> {
    mice: &'a [u16],
    swatches: &'a mut Vec<Rgb>,
    studio: &'a mut crate::ui::studio::State,
}
mod controls;
pub(super) use controls::Draft;
mod effect;
mod files;
mod panel;
mod rack;
use crate::studio::{Blend, Kind, Layer, Output, Program, Rgb, Timeline};
use std::borrow::Cow;
use std::time::Instant;
type Zones = BTreeMap<Output, Vec<(u8, &'static str)>>;

use crate::ui::studio::output_name;

#[derive(Clone, Copy, PartialEq)]
enum Handle {
    Start,
    End,
    Slide,
    Order,
}
impl Handle {
    fn hit(pos: Pos2, clip: Rect, left: Rect) -> Option<Self> {
        if left.contains(pos) {
            return Some(Self::Order);
        }
        if !clip.expand(2.).contains(pos) {
            return None;
        }
        let grip = (clip.width() * 0.28).min(6.);
        Some(if pos.x <= clip.left() + grip {
            Self::Start
        } else if pos.x >= clip.right() - grip {
            Self::End
        } else {
            Self::Slide
        })
    }
    fn cursor(self, drag: bool) -> CursorIcon {
        match self {
            Self::Start | Self::End => CursorIcon::ResizeHorizontal,
            _ if drag => CursorIcon::Grabbing,
            _ => CursorIcon::Grab,
        }
    }
}
#[derive(Clone, Copy)]
struct Drag {
    source: usize,
    origin_x: f32,
    start: u32,
    end: u32,
    mode: Handle,
}
impl Drag {
    fn apply(self, l: &mut Layer, dx: f32, length: u32) {
        let shift = |point: u32| (point as f32 + dx).round().clamp(0., length as f32) as u32;
        match self.mode {
            Handle::Start => l.start = shift(self.start).min(self.end - 1),
            Handle::End => l.end = shift(self.end).max(self.start + 1),
            Handle::Slide => {
                let duration = self.end.saturating_sub(self.start).clamp(1, length);
                l.start = shift(self.start).min(length - duration);
                l.end = l.start + duration;
            }
            Handle::Order => {}
        }
    }
}

/// egui's drag_delta is zero on release. Keep the last held point so that
/// only the remaining movement up to release is applied to a pan or resize.
fn drag_step(response: &Response) -> Option<Vec2> {
    let key = response.id.with("drag-position");
    if response.dragged() {
        let at = edit_position(response)?;
        response.ctx.data_mut(|m| m.insert_temp(key, at));
        Some(response.drag_delta())
    } else if response.drag_stopped() {
        let last = response.ctx.data_mut(|m| m.remove_temp::<Pos2>(key))?;
        let delta = edit_position(response)? - last;
        (delta != Vec2::ZERO).then_some(delta)
    } else {
        None
    }
}

#[derive(Default)]
pub(super) struct Editor {
    name: String,
    selected: usize,
    position: u32,
    draft: Timeline,
    animation: Option<(Instant, u32)>,
    loaded: Option<String>,
    origin: Option<Output>,
    pending: Option<controls::Intent>,
    leave: bool,
    files: Option<Box<files::Transfer>>,
    moving: Option<Drag>,
    history: Vec<Timeline>,
    redo: Vec<Timeline>,
    edit_start: Option<Timeline>,
    canvas: canvas::Canvas,
    rack: rack::Rack,
    colors: colors::Stops,
    hide_layers: bool,
    hide_properties: bool,
    properties_width: Option<f32>,
    /// The misc menu asked for the timeline name field to take focus.
    focus_name: bool,
    follow: controls::Follow,
}

// Keep Visibility and Opacity above the palette in a narrow window.
// Undo the app's automatic zoom to recover the native logical width.
fn studio_narrow(ui: &Ui) -> bool {
    ui.ctx().content_rect().width() * ui.ctx().zoom_factor() < 1000.
}

// Egui can wrap just the slider track, leaving the value and caption
// past the end of a toolbar. Reserve the whole row before laying it out.
fn labeled_slider<T: emath::Numeric>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    configure: impl FnOnce(Slider<'_>) -> Slider<'_>,
) -> Response {
    // A wrapped row may have grown wider than the visible properties pane.
    // Leave room for the editable percentage and the scrollbar as well.
    let padding = 68. + ui.spacing().item_spacing.x * 2.;
    let label_width = text_width(ui, label, 14.) + 4.;
    let width = ui
        .max_rect()
        .width()
        .min((ui.clip_rect().right() - ui.max_rect().left() - 4.).max(1.))
        .min(ui.spacing().slider_width + padding + label_width);
    let track = width - padding - label_width;
    let stacked = track < 72.;
    let layout = if stacked {
        Layout::top_down(Align::Min)
    } else {
        Layout::left_to_right(Align::Center)
    };
    ui.allocate_ui_with_layout(vec2(width, ui.spacing().interact_size.y), layout, |ui| {
        if stacked {
            let caption = ui.label(label);
            ui.spacing_mut().slider_width = (width - padding).max(32.);
            ui.add(numeric_slider(value, range, configure))
                .labelled_by(caption.id)
        } else {
            ui.spacing_mut().slider_width = track;
            // Slider::text associates the label with both the rail and
            // the editable number, including before the field gets focus.
            ui.add(numeric_slider(value, range, |s| configure(s).text(label)))
        }
    })
    .inner
}

fn preview_chip(ui: &mut Ui, rgb: Rgb, level: u8, label: &str) {
    let text = ui
        .painter()
        .layout_no_wrap(label.into(), FontId::proportional(14.), INK);
    let (r, _) = ui.allocate_exact_size(vec2(32. + text.size().x, 24.), Sense::hover());
    ui.painter().rect_filled(
        Rect::from_min_size(r.min + vec2(0., 2.), vec2(24., 20.)),
        3,
        swatch(rgb).gamma_multiply(level as f32 / 100.),
    );
    ui.painter().galley(
        pos2(r.left() + 30., r.center().y - text.size().y / 2.),
        text,
        INK,
    );
}

// A deterministic level sweep keeps audio gradients visible when scrubbing
// or playing the editor preview. It never opens the system audio meter.
fn preview_level(ms: u32, length: u32) -> f32 {
    let cycle = length.clamp(100, 2000);
    let phase = ((ms % cycle) as f32 / cycle as f32 + 0.25).fract();
    1. - (phase * 2. - 1.).abs()
}

// Leave room for combining marks and glyphs that extend left of their origin
// at the top of a scroll area.
const HEADING_INSET: f32 = 4.;

fn panel_heading(ui: &mut Ui, label: &str) {
    ui.add_space(HEADING_INSET);
    Frame::new()
        .inner_margin(Margin::symmetric(3, 0))
        .show(ui, |ui| overline(ui, label));
}

// Reserve a bounded rectangle before drawing any panel. Long layer lists
// and properties scroll within their own column, not over the timeline.
fn panel(
    ui: &mut Ui,
    id: &'static str,
    width: f32,
    height: f32,
    scroll: bool,
    contents: impl FnOnce(&mut Ui),
) {
    let (bounds, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    ui.painter().rect_filled(bounds, 3, Color32::from_gray(26));
    let mut column = child(ui, bounds.shrink(10.), id);
    column.spacing_mut().item_spacing.x = 7.;
    if scroll {
        ScrollArea::vertical()
            .id_salt("panel-scroll")
            .auto_shrink([false, false])
            .show(&mut column, contents);
    } else {
        contents(&mut column);
    }
}

/// The line between two panels. It's always visible, so people find it.
fn grip_line(ui: &Ui, r: Rect, handle: &Response) {
    let ink = if handle.hovered() || handle.dragged() {
        GREEN
    } else {
        Color32::from_gray(72)
    };
    ui.painter()
        .vline(r.center().x, r.y_range(), Stroke::new(2., ink));
}

/// The COLOR section of the right column (overline, stops editor and the
/// Ambient eyedropper). Split out so narrow windows can draw it after the
/// core properties, keeping Visible and Opacity above the fold.
fn color_section(
    ui: &mut Ui,
    l: &mut Layer,
    colors: &mut colors::Stops,
    position: u32,
    selected: usize,
    ambient: Option<crate::studio::ambient::Preset>,
    palette: &mut Palette<'_>,
) {
    if panel::color(l.kind, l.motion.palette) == panel::ColorMode::None {
        *colors = colors::Stops::default();
        return;
    }
    overline(ui, &crate::i18n::uppercase(tr("Color")));
    ui.add_space(4.);
    colors.show(
        ui,
        l,
        position,
        selected,
        palette.swatches,
        palette.studio.ambient_preview_open(),
    );
    if colors.active_color(l).is_some()
        && let Some(rgb) = palette
            .studio
            .color_preview(ui, ambient, colors.eyedropper_armed())
    {
        colors.apply_picked(l, rgb);
    }
    ui.add_space(6.);
}

fn workspace_height(available: f32) -> f32 {
    // Allow a compact but usable editor on short windows; the outer
    // workspace can scroll if even that minimum does not fit.
    (available - 36.).clamp(344., 720.)
}

fn title_field(ui: &mut Ui, title: &mut String, placeholder: &str, width: f32) -> Response {
    let id = ui.make_persistent_id(("studio-name", placeholder));
    let placeholder = tr(placeholder);
    if ui.memory(|m| m.has_focus(id)) || title.is_empty() {
        return ui.add(
            TextEdit::singleline(title)
                .desired_width(width)
                .id(id)
                .hint_text(placeholder)
                .char_limit(48),
        );
    }
    let response = ui.add(
        TextEdit::singleline(title)
            .desired_width(width)
            .id(id)
            .text_color(Color32::TRANSPARENT)
            .char_limit(48),
    );
    let r = response.rect;
    let text = input_line(ui, title, 14., r.width() - 10., INK);
    ui.painter()
        .galley(r.left_center() + vec2(5., -text.size().y * 0.5), text, INK);
    response.on_hover_text(title.as_str())
}
fn swatch(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}
// The engine treats a layer with the effect's built-in name as unnamed
// and follows effect changes. Never change a stored name just to render it.
fn effect_label(kind: Kind) -> &'static str {
    if kind == Kind::Spectrum {
        tr("Spectrum Cycling")
    } else {
        tr(kind.label())
    }
}

fn layer_label(layer: &Layer) -> &str {
    if layer.name == layer.kind.label() {
        effect_label(layer.kind)
    } else {
        &layer.name
    }
}

use crate::ui::studio::blend_label;

impl Editor {
    fn load(&mut self, name: &str, t: Timeline) {
        let preview_height = self.canvas.preview_height;
        *self = Self {
            name: name.into(),
            hide_layers: self.hide_layers,
            hide_properties: self.hide_properties,
            properties_width: self.properties_width,
            loaded: (!name.is_empty()).then(|| name.to_owned()),
            rack: rack::Rack {
                width: self.rack.width,
                effects: self.rack.effects,
                ..Default::default()
            },
            draft: t,
            ..Default::default()
        };
        self.canvas.preview_height = preview_height;
    }
    fn remember(&mut self, old: Timeline) {
        if old != self.draft && self.history.last() != Some(&old) {
            if self.history.len() >= 60 {
                self.history.remove(0);
            }
            self.history.push(old);
            self.redo.clear();
        }
    }
    fn resize(&mut self, length: u32) {
        let old = self.draft.length;
        for l in &mut self.draft.layers {
            let scaled = |x: u32| (u64::from(x) * u64::from(length) / u64::from(old)) as u32;
            l.start = scaled(l.start).min(length - 1);
            l.end = scaled(l.end).clamp(l.start + 1, length);
        }
        self.draft.length = length;
        self.position = self.position.min(length - 1);
    }
    fn toolbar(&mut self, ui: &mut Ui) {
        let history_idle = self.moving.is_none() && self.edit_start.is_none();
        let can_undo =
            history_idle && ui.ctx().memory(|m| m.focused().is_none()) && ui.is_enabled();
        let redo = can_undo
            && ui.input_mut(|i| {
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || i.consume_key(Modifiers::COMMAND, Key::Y)
            });
        let undo = can_undo && !redo && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z));
        if (ui
            .add_enabled(
                history_idle && !self.history.is_empty(),
                Button::new(tr("Undo")),
            )
            .clicked()
            || undo)
            && let Some(old) = self.history.pop()
        {
            self.redo.push(std::mem::replace(&mut self.draft, old));
        }
        if (ui
            .add_enabled(
                history_idle && !self.redo.is_empty(),
                Button::new(tr("Redo")),
            )
            .clicked()
            || redo)
            && let Some(next) = self.redo.pop()
        {
            self.history.push(std::mem::replace(&mut self.draft, next));
        }
        let playing = self.animation.is_some();
        if command(
            ui,
            if playing {
                tr("Pause preview")
            } else {
                tr("Play preview")
            },
        )
        .clicked()
        {
            self.animation = (!playing).then(|| {
                self.canvas.preview_phases.get_or_insert_default();
                (Instant::now(), self.position)
            });
        }
    }
    /// Rewind, play position, duration and brightness stay with the timeline
    /// strip under the canvas.
    fn timeline_controls(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            if command(ui, tr("Rewind")).clicked() {
                self.animation = None;
                self.canvas.preview_phases = None;
                self.position = 0;
            }
            ui.label(format!("{:.2} s", self.position as f32 / 1000.));
            let mut length = self.draft.length;
            ui.label(tr("Duration"));
            if ui
                .add(numeric_drag(
                    &mut length,
                    100..=crate::studio::MAX_LENGTH,
                    |field| field.speed(10).suffix(" ms"),
                ))
                .changed()
            {
                self.resize(length);
            }
            ui.spacing_mut().slider_width = 135.;
            labeled_slider(ui, tr("Brightness"), &mut self.draft.level, 0..=100, |s| {
                s.suffix("%")
            });
        });
    }
    fn tracks(&mut self, ui: &mut Ui) {
        let length = self.draft.length;
        let to_time = |fraction: f32| (fraction.clamp(0., 1.) * length as f32).round() as u32;
        let rows = self.draft.layers.len();
        let title = tr("TIMELINE");
        let label = (ui.available_width() * 0.24)
            .max(text_width(ui, title, 13.) + 8.)
            .clamp(92., 210.);
        let (r, s) =
            ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::click_and_drag());
        let range = (r.left() + label)..=r.right().max(r.left() + label + 8.);
        let x = |ms: u32| lerp(range.clone(), ms as f32 / length as f32);
        if primary_pointer(&s)
            && (s.dragged() || s.drag_stopped() || s.clicked())
            && let Some(p) = edit_position(&s)
        {
            self.animation = None;
            self.position = to_time((p.x - x(0)) / (x(length) - x(0))).min(length - 1);
        }
        ui.painter().text(
            r.left_center(),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(13.),
            SOFT,
        );
        let span = *range.end() - *range.start();
        let width = text_width(ui, &format!("{:.2}s", length as f32 / 1000.), 12.) + 8.;
        let steps = if span >= 5. * width {
            4
        } else if span >= 3. * width {
            2
        } else {
            1
        };
        for i in 0..=steps {
            let time = i * length / steps;
            let anchor = if i == 0 {
                Align2::LEFT_CENTER
            } else if i == steps {
                Align2::RIGHT_CENTER
            } else {
                Align2::CENTER_CENTER
            };
            ui.painter().text(
                pos2(x(time), r.center().y),
                anchor,
                format!("{:.2}s", time as f32 / 1000.),
                FontId::proportional(12.),
                SOFT,
            );
        }
        let mut reorder = None;
        let mut reorder_released = false;
        // A reorder target can be drawn before the row being dragged.
        let pointer = ui
            .ctx()
            .drag_stopped_id()
            .and_then(|id| ui.ctx().read_response(id))
            .and_then(|source| edit_position(&source))
            .or_else(|| ui.input(|i| i.pointer.interact_pos()));
        ScrollArea::vertical()
            .id_salt("tracks")
            .max_height(ui.available_height().clamp(35., 240.))
            .show(ui, |ui| {
                for (i, l) in self.draft.layers.iter_mut().enumerate() {
                    ui.push_id(i, |ui| {
                        let (r, s) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 35.),
                            Sense::click_and_drag(),
                        );
                        let painter = ui.painter();
                        painter.rect_filled(
                            r,
                            2,
                            if self.selected == i {
                                Color32::from_rgb(31, 58, 29)
                            } else {
                                Color32::from_gray(34)
                            },
                        );
                        let left = Rect::from_min_max(r.min, pos2(x(0) - 5., r.bottom()));
                        for col in [6., 10.] {
                            for dy in [-6., -2., 2., 6.] {
                                painter.circle_filled(
                                    left.left_center() + vec2(col, dy),
                                    1.35,
                                    SOFT,
                                );
                            }
                        }
                        let color = if l.enabled() { INK } else { SOFT };
                        let name = input_line(ui, layer_label(l), 14., left.width() - 22., color);
                        painter.galley(
                            left.left_center() + vec2(18., -name.size().y / 2.),
                            name,
                            color,
                        );
                        let clip = Rect::from_min_max(
                            pos2(x(l.start), r.top() + 4.),
                            pos2(x(l.end).max(x(l.start) + 1.), r.bottom() - 4.),
                        );
                        // Share each edge between its two triangles so anti-aliasing
                        // never reveals the track beneath the gradient.
                        let pieces = if l.kind == Kind::Static {
                            1
                        } else {
                            clip.width().clamp(1., 90.) as u32
                        };
                        let mut strip = Mesh::default();
                        for n in 0..=pieces {
                            let phase = n as f32 / pieces as f32;
                            let x = clip.left() + clip.width() * phase;
                            let col = l
                                .sample(phase, 0, Some((phase * 100.) as u8), phase)
                                .unwrap_or_default();
                            let color =
                                swatch(col).gamma_multiply(if l.enabled() { 0.83 } else { 0.20 });
                            strip.colored_vertex(pos2(x, clip.top()), color);
                            strip.colored_vertex(pos2(x, clip.bottom()), color);
                            if n != 0 {
                                let i = n * 2;
                                strip.indices.extend([i - 2, i, i + 1, i - 2, i + 1, i - 1]);
                            }
                        }
                        painter.add(Shape::mesh(strip));
                        if self.selected == i {
                            painter.rect_stroke(
                                clip,
                                2,
                                Stroke::new(1., GREEN),
                                StrokeKind::Inside,
                            );
                        }
                        if self.selected == i && clip.width() > 16. {
                            for x in [clip.left() + 3., clip.right() - 3.] {
                                painter.line_segment(
                                    [pos2(x, clip.top() + 6.), pos2(x, clip.bottom() - 6.)],
                                    Stroke::new(1.5, Color32::WHITE),
                                );
                            }
                        }
                        let cursor = x(self.position);
                        line(
                            ui,
                            pos2(cursor, r.top()),
                            pos2(cursor, r.bottom()),
                            Color32::WHITE,
                        );
                        let dragged_to = primary_drag_position(&s);
                        if s.clicked() || dragged_to.is_some() && s.drag_started() {
                            self.selected = i;
                        }
                        if let Some(handle) = s.hover_pos().and_then(|p| Handle::hit(p, clip, left))
                        {
                            ui.ctx().set_cursor_icon(handle.cursor(false));
                        }
                        if s.drag_started()
                            && let Some((at, delta)) = dragged_to.zip(s.total_drag_delta())
                            && let Some(mode) = Handle::hit(at - delta, clip, left)
                        {
                            self.moving = Some(Drag {
                                source: i,
                                origin_x: at.x - delta.x,
                                start: l.start,
                                end: l.end,
                                mode,
                            });
                            self.animation = None;
                        }
                        if let Some(drag) = self.moving {
                            if dragged_to.is_some()
                                && drag.mode == Handle::Order
                                && drag.source == i
                                && s.drag_stopped()
                            {
                                reorder_released = true;
                            }
                            if drag.mode == Handle::Order
                                && let Some(p) = pointer
                            {
                                let half = ui.spacing().item_spacing.y * 0.5;
                                if (p.y >= r.top() - half || i == 0)
                                    && (p.y < r.bottom() + half || i + 1 == rows)
                                {
                                    let below = p.y > r.center().y;
                                    let y = if below { r.bottom() - 1. } else { r.top() + 1. };
                                    let gap = i + usize::from(below);
                                    line(ui, pos2(r.left(), y), pos2(r.right(), y), GREEN);
                                    reorder =
                                        Some((drag.source, gap - usize::from(gap > drag.source)));
                                    let scroll = ui.clip_rect();
                                    if scroll.intersects(r)
                                        && (p.y < scroll.top() + 8. || p.y > scroll.bottom() - 8.)
                                    {
                                        ui.scroll_to_rect(r.expand(22.), None);
                                    }
                                }
                            }
                            if drag.source == i
                                && let Some(p) = dragged_to
                            {
                                drag.apply(l, (p.x - drag.origin_x) / span * length as f32, length);
                                if s.dragged() {
                                    ui.ctx().set_cursor_icon(drag.mode.cursor(true));
                                }
                            }
                        }
                        if s.hovered() && s.hover_pos().is_some_and(|p| left.contains(p)) {
                            s.on_hover_text(trf!("{0} · Drag to reorder layers", layer_label(l)));
                        }
                    });
                }
            });
        if !ui.input(|i| i.pointer.primary_down()) {
            if let Some((source, dest)) = reorder
                && reorder_released
                && ui.input(|i| i.pointer.button_released(PointerButton::Primary))
                && source != dest
                && source < rows
                && dest < rows
            {
                let folder = self.draft.layers[dest].folder.clone();
                self.selected = self.draft.move_layers(
                    source..source + 1,
                    dest + usize::from(dest > source),
                    folder,
                );
            }
            self.moving = None;
        }
    }
    fn properties(
        &mut self,
        ui: &mut Ui,
        zones: &Zones,
        maps: &canvas::Maps,
        palette: &mut Palette<'_>,
    ) {
        let l = &mut self.draft.layers[self.selected];
        panel_heading(ui, &crate::i18n::uppercase(effect_label(l.kind)));
        ui.add_space(7. - HEADING_INSET);
        ui.spacing_mut().slider_width = 109.;
        ui.spacing_mut().combo_width = 80.;
        ui.horizontal_wrapped(|ui| {
            let mut label = layer_label(l).to_owned();
            let name_response =
                title_field(ui, &mut label, "Layer name", ui.available_width() - 10.);
            if name_response.changed() {
                l.name = label;
            }
            if std::mem::take(&mut self.canvas.rename) {
                name_response.request_focus();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ComboBox::from_id_salt("kind")
                .width((text_width(ui, effect_label(l.kind), 14.) + 44.).clamp(84., 224.))
                .selected_text(effect_label(l.kind))
                .show_ui(ui, |ui| {
                    for kind in Kind::ALL {
                        if (kind != Kind::Audio || crate::meter::AVAILABLE)
                            && ui
                                .selectable_label(l.kind == kind, effect_label(kind))
                                .clicked()
                        {
                            l.change(kind);
                            ui.close();
                        }
                    }
                });
            ComboBox::from_id_salt("blend")
                .width((text_width(ui, blend_label(l.blend), 14.) + 44.).clamp(84., 224.))
                .selected_text(blend_label(l.blend))
                .show_ui(ui, |ui| {
                    for b in Blend::ALL {
                        ui.selectable_value(&mut l.blend, b, blend_label(b));
                    }
                });
        });
        let narrow = studio_narrow(ui);
        if !narrow {
            color_section(
                ui,
                l,
                &mut self.colors,
                self.position,
                self.selected,
                self.draft.ambient,
                palette,
            );
        }
        overline(ui, tr("PROPERTIES"));
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(l.editor_visible_mut(), tr("Visible"));
            if small(ui, tr("Reset effect")).clicked() {
                l.reset();
            }
        });
        ui.horizontal_wrapped(|ui| {
            labeled_slider(ui, tr("Opacity"), &mut l.opacity, 0..=100, |s| {
                s.suffix("%")
            });
            let spec = panel::spec(l.kind);
            match spec.reverse {
                panel::ReverseRule::Hidden => {}
                panel::ReverseRule::Reverse => {
                    ui.checkbox(&mut l.reverse, tr("Reverse"));
                }
                panel::ReverseRule::Counterclockwise => {
                    ui.checkbox(&mut l.reverse, tr("Counterclockwise"));
                }
            }
            if spec.angle {
                ui.label(tr("Angle"));
                ui.add(numeric_drag(&mut l.angle, 0..=359, |field| {
                    field.suffix("°")
                }));
            }
        });
        ui.horizontal_wrapped(|ui| {
            if crate::ui::studio::offline_layer(l) {
                // The canvas has its own All button that preserves the
                // selected regional layout, including for Reactive.
                return;
            }
            ui.label(tr("Zones"));
            if ui
                .selectable_label(
                    !l.selection_cleared() && l.mask.is_empty() && l.pixels.is_none(),
                    tr("All zones"),
                )
                .clicked()
            {
                l.select_all();
            }
            let available: BTreeMap<_, _> = zones
                .iter()
                .filter(|(t, _)| l.target.is_none_or(|v| v == **t))
                .flat_map(|(_, items)| items.iter().copied())
                .collect();
            if l.target.is_some() && available.is_empty() && l.pixels.is_none() {
                ui.label(tr("Device unavailable"));
            }
            for (id, label) in available {
                if ui
                    .selectable_label(l.mask.contains(&id), tr(label))
                    .clicked()
                {
                    if l.mask.remove(&id) {
                        if l.mask.is_empty() {
                            l.clear_selection();
                        }
                    } else {
                        if l.selection_cleared() || l.pixels.is_some() {
                            l.select_all();
                        }
                        l.mask.insert(id);
                    }
                }
            }
        });
        if narrow {
            color_section(
                ui,
                l,
                &mut self.colors,
                self.position,
                self.selected,
                self.draft.ambient,
                palette,
            );
        }
        effect::properties(ui, l, &mut self.canvas.center);
        overline(ui, tr("PLAYBACK"));
        ui.add_space(4.);
        Grid::new("layer-time").num_columns(2).show(ui, |ui| {
            ui.label(tr("Start time"));
            ui.add(numeric_drag(&mut l.start, 0..=l.end - 1, |field| {
                field.suffix(" ms")
            }));
            ui.end_row();
            ui.label(tr("End time"));
            ui.add(numeric_drag(
                &mut l.end,
                l.start + 1..=self.draft.length,
                |field| field.suffix(" ms"),
            ));
        });
        effect::playback(ui, l);
        effect::triggers(
            ui,
            &mut self.draft,
            self.selected,
            &mut self.canvas.simulated_buttons,
            maps,
            palette.mice,
        );
    }
    fn zone_preview(&self, ui: &mut Ui, target: Output, items: &[(u8, &str)], battery: Option<u8>) {
        let selected = self.canvas.preview(ui, self.draft.selected(target));
        if selected.matrix_layout().is_some() || !items.iter().any(|(id, _)| selected.uses(*id)) {
            return;
        }
        let peak = preview_level(self.position, selected.length);
        ui.horizontal_wrapped(|ui| {
            ui.label(output_name(target));
            for (rank, &(id, label)) in items.iter().enumerate() {
                if selected.uses(id)
                    && let Ok(rgb) = selected.sample(self.position, id, rank, battery, peak)
                {
                    preview_chip(ui, rgb, selected.level, tr(label));
                }
            }
        });
    }
    /// Keep the save and device controls above the scrollable canvas.
    /// Capture the draft after undo/redo and before any selection change.
    fn shell(
        &mut self,
        ui: &mut Ui,
        p: &Preferences,
        zones: &Zones,
        maps: &canvas::Maps,
        apply: Option<(&crate::ui::studio::ApplyButton, &mut bool)>,
    ) -> (bool, bool, Option<controls::Intent>, Timeline, bool) {
        // A tab/device change can interrupt a gesture while the Studio is
        // hidden. Commit that edit once, but never reorder on a later click.
        if !ui.input(|i| i.pointer.primary_down() || i.pointer.primary_released())
            && !self.canvas.nudging(ui)
        {
            self.moving = None;
            if let Some(old) = self.edit_start.take() {
                self.remember(old);
            }
        }
        if let Some((since, at)) = self.animation {
            self.position = ((u128::from(at) + since.elapsed().as_millis())
                % u128::from(self.draft.length)) as u32;
            ui.ctx().request_repaint_after(Duration::from_millis(30));
        }
        self.selected = self.selected.min(self.draft.layers.len() - 1);
        self.position = self.position.min(self.draft.length - 1);
        let mut save = false;
        let mut copy = false;
        let mut request: Option<controls::Intent> = None;
        let mut original = None;
        let mut applied = false;
        ui.spacing_mut().item_spacing.x = 5.;
        ui.spacing_mut().button_padding.x = 8.;
        ui.horizontal_wrapped(|ui| {
            let (enter, duplicated, action) = self.header(ui, p);
            save |= enter;
            copy = duplicated;
            request = action;
            if let Some((button, auto)) = apply {
                applied = button.show(ui);
                controls::auto_apply(ui, auto);
            }
            self.toolbar(ui);
            original = Some(self.draft.clone());
            self.canvas
                .choose(ui, &mut self.draft.layers[self.selected], zones);
            if self.hide_properties {
                save |= self.save_button(ui, p);
            }
        });
        ui.horizontal_wrapped(|ui| {
            let all = self
                .canvas
                .covers_several(&self.draft, self.selected, zones);
            self.canvas.tools(ui, all);
            if let Some(board) = self.quick_board(zones, maps) {
                board.quick(
                    ui,
                    &mut self.draft.layers[self.selected],
                    &mut self.canvas.picks,
                );
            } else if self.canvas.overview_visible(all) {
                let layer = &mut self.draft.layers[self.selected];
                canvas::desk::quick(ui, layer, &self.canvas.picks);
            }
            ui.separator();
            if ui
                .selectable_label(!self.hide_layers, tr("EFFECT LAYERS"))
                .clicked()
            {
                self.hide_layers = !self.hide_layers;
            }
            let properties = if studio_narrow(ui) {
                tr("Properties")
            } else {
                tr("PROPERTIES")
            };
            if ui
                .selectable_label(!self.hide_properties, properties)
                .clicked()
            {
                self.hide_properties = !self.hide_properties;
            }
        });
        let original = original.expect("the studio shell draws its first row");
        (save, copy, request, original, applied)
    }

    #[cfg(test)]
    fn draw(&mut self, ui: &mut Ui, zones: &Zones, maps: &canvas::Maps, battery: Option<u8>) {
        let prefs = Preferences::default();
        let available = ui.available_height();
        let (_, _, _, original, _) = self.shell(ui, &prefs, zones, maps, None);
        let _ = self.draw_workspace(
            ui,
            &prefs,
            zones,
            maps,
            battery,
            original,
            available,
            Palette {
                mice: &[],
                swatches: &mut Vec::new(),
                studio: &mut Default::default(),
            },
        );
    }

    fn workspace_min_width(&self) -> f32 {
        let layers = if self.hide_layers { 0. } else { 250. + 6. };
        let properties = if self.hide_properties { 0. } else { 254. + 6. };
        layers + 300. + properties
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_workspace(
        &mut self,
        ui: &mut Ui,
        p: &Preferences,
        zones: &Zones,
        maps: &canvas::Maps,
        battery: Option<u8>,
        original: Timeline,
        available: f32,
        mut palette: Palette<'_>,
    ) -> bool {
        let mut save = false;
        if self
            .draft
            .layers
            .iter()
            .any(|l| l.enabled() && l.kind == Kind::Audio)
        {
            caption(ui, tr("Audio Meter previews use simulated levels."));
            caption(ui, tr("Choose a playback output in Settings > Lighting."));
        }
        let width = ui.available_width();
        let side = if self.hide_properties {
            0.
        } else {
            let reserve = if self.hide_layers { 340. } else { 600. };
            self.properties_width
                .unwrap_or(254.)
                .clamp(254., (width - reserve).clamp(254., 410.))
        };
        let height = workspace_height(available);
        let gap = 6.;
        let left = if self.hide_layers {
            0.
        } else {
            self.rack
                .width
                .clamp(250., (width - side - 438.).clamp(250., 450.))
        };
        let gaps = gap * (u8::from(!self.hide_layers) + u8::from(!self.hide_properties)) as f32;
        let middle = (width - left - side - gaps).max(220.);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.horizontal_top(|ui| {
                if !self.hide_layers {
                    panel(ui, "layers-panel", left, height, false, |ui| {
                        self.layer_panel(ui, height);
                    });
                    let (r, handle) =
                        ui.allocate_exact_size(vec2(gap, height), Sense::click_and_drag());
                    let handle = handle.on_hover_and_drag_cursor(CursorIcon::ResizeHorizontal);
                    grip_line(ui, r, &handle);
                    if primary_pointer(&handle)
                        && let Some(delta) = drag_step(&handle)
                    {
                        self.rack.width = left + delta.x;
                    }
                    if handle.double_clicked() {
                        self.rack.width = 250.;
                    }
                }
                panel(ui, "canvas-panel", middle, height, true, |ui| {
                    // Allow scrolling if a translated control wraps, even when
                    // the timeline and preview already use all the space.
                    ui.set_max_height((height - 20.).max(1.));
                    self.canvas(ui, zones, maps, battery);
                    // Vertical divider: resize the preview without editing the timeline.
                    let (r, handle) = ui.allocate_exact_size(
                        vec2(ui.available_width(), 8.),
                        Sense::click_and_drag(),
                    );
                    let handle = handle.on_hover_and_drag_cursor(CursorIcon::ResizeVertical);
                    ui.painter().rect_filled(
                        r.shrink2(vec2(0., 3.)),
                        1,
                        if handle.hovered() || handle.dragged() {
                            GREEN
                        } else {
                            EDGE
                        },
                    );
                    if handle.double_clicked() {
                        self.canvas.preview_height = None;
                    } else if primary_pointer(&handle)
                        && let Some(delta) = drag_step(&handle)
                        && let Some(drawn) = self.canvas.drawn_preview_height
                    {
                        self.canvas.preview_height = Some((drawn + delta.y).clamp(80., 640.));
                    }
                    ui.add_space(5.);
                    self.timeline_controls(ui);
                    self.tracks(ui);
                });
                if !self.hide_properties {
                    let (r, handle) =
                        ui.allocate_exact_size(vec2(gap, height), Sense::click_and_drag());
                    let handle = handle.on_hover_and_drag_cursor(CursorIcon::ResizeHorizontal);
                    grip_line(ui, r, &handle);
                    if handle.double_clicked() {
                        self.properties_width = None;
                    } else if primary_pointer(&handle)
                        && let Some(delta) = drag_step(&handle)
                    {
                        self.properties_width = Some((side - delta.x).clamp(254., 410.));
                    }
                    panel(ui, "properties-panel", side, height, false, |ui| {
                        let footer = ui.spacing().interact_size.y + 34.;
                        let scroll = (ui.available_height() - footer).max(80.);
                        ScrollArea::vertical()
                            .id_salt("panel-scroll")
                            .max_height(scroll)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let scope = ui.id().with(("timeline", &self.loaded, self.origin));
                                ui.push_id(scope, |ui| {
                                    self.properties(ui, zones, maps, &mut palette)
                                });
                            });
                        ui.separator();
                        save |= self.save_button(ui, p);
                    });
                }
            });
        });
        // Keep disconnected zones separate from connected outputs and from
        // one another. Their IDs are scoped to the model in the saved layer.
        let mut offline = Zones::new();
        for target in self.draft.layers.iter().filter_map(|l| l.target) {
            if !zones.contains_key(&target)
                && !offline.contains_key(&target)
                && let Some(items) = canvas::offline_zones(target)
            {
                offline.insert(target, items);
            }
        }
        let peak = preview_level(self.position, self.draft.length);
        if zones.is_empty()
            && offline.is_empty()
            && self.draft.layers.iter().all(|l| l.target.is_none())
            && let Ok(rgb) = self.canvas.preview(ui, Cow::Borrowed(&self.draft)).sample(
                self.position,
                0,
                0,
                battery,
                peak,
            )
        {
            preview_chip(ui, rgb, self.draft.level, tr("Preview"));
        }
        for (&target, items) in zones.iter().chain(&offline) {
            self.zone_preview(ui, target, items, battery);
        }

        let held = ui.input(|i| i.pointer.primary_down()) || self.canvas.nudging(ui);
        self.record_edit(original, held);
        save
    }

    fn record_edit(&mut self, original: Timeline, dragging: bool) {
        if dragging {
            if original != self.draft {
                self.edit_start.get_or_insert(original);
            }
        } else {
            let old = self.edit_start.take().unwrap_or(original);
            self.remember(old);
        }
    }
}

/// The last move and button release can arrive in a single paint.
#[cfg(test)]
fn drag_with_release_motion(from: Pos2, to: Pos2) -> [Vec<Event>; 3] {
    let [hover, press, movement, release] =
        crate::ui::test_input::drag(from, to, PointerButton::Primary);
    [
        vec![hover, press],
        vec![Event::PointerMoved(from.lerp(to, 0.5))],
        vec![movement, release],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_parts_of_a_studio_slider_share_the_inline_label() {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut level = 50_u8;
        let out = crate::ui::test_input::frame(&ctx, 540., vec![], |ui| {
            labeled_slider(ui, tr("Brightness"), &mut level, 0..=100, |s| s.suffix("%"));
        });
        let tree = out.platform_output.accesskit_update.unwrap();
        let mut controls = 0;
        for (_, node) in tree.nodes {
            if node.supports_action(accesskit::Action::Increment) {
                controls += 1;
                assert!(!node.labelled_by().is_empty(), "{:?}", node.role());
            }
        }
        assert_eq!(controls, 2);
    }

    #[test]
    fn the_translated_title_clears_the_first_timestamp_on_narrow_timelines() {
        let ctx = Context::default();
        let old = crate::i18n::Language::current();
        let mut editor = Editor::default();
        editor.draft.length = 300_000;
        for &lang in crate::i18n::Language::ALL {
            lang.activate();
            crate::ui::style::configure_fonts(&ctx);
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(280.);
                editor.tracks(ui);
            });
            let bounds = |label: &str| {
                frame
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        Shape::Text(text) if text.galley.text() == label => {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing {lang:?} {label}"))
            };
            assert!(
                bounds(tr("TIMELINE")).right() < bounds("0.00s").left(),
                "{lang:?}"
            );
        }
        old.activate();
    }

    #[test]
    fn spectrum_keeps_the_existing_stored_name_and_respects_custom_names() {
        let mut layer = Layer::new(Kind::Spectrum, 4000);
        assert_eq!(layer.name, "Spectrum");
        assert_eq!(layer_label(&layer), tr("Spectrum Cycling"));
        layer.name = "Spectrum Cycling".into();
        layer.change(Kind::Wave);
        assert_eq!(layer.name, "Spectrum Cycling");
    }

    #[test]
    fn gamer_room_workspace_height_tracks_available_viewport() {
        assert_eq!(workspace_height(200.), 344.);
        assert_eq!(workspace_height(600.), 564.);
        assert_eq!(workspace_height(900.), 720.);
    }

    #[test]
    fn gamer_room_studio_layout_is_not_a_timeline_edit() {
        let mut editor = Editor::default();
        let original = editor.draft.clone();
        editor.hide_layers = true;
        editor.hide_properties = true;
        editor.canvas.preview_height = Some(430.);
        editor.properties_width = Some(320.);
        assert!(editor.draft == original);
        editor.load("Scene", original.clone());
        assert!(editor.hide_layers && editor.hide_properties);
        assert_eq!(editor.canvas.preview_height, Some(430.));
        assert_eq!(editor.properties_width, Some(320.));
        assert!(editor.draft == original);
    }

    #[test]
    fn gamer_room_all_devices_preview_does_not_retarget_the_draft() {
        let mut editor = Editor::default();
        let original = editor.draft.clone();
        let zones: Zones = [
            (Output::Product(0x0c08), vec![(5, "Backlight")]),
            (Output::Product(0x0f1d), vec![(5, "Backlight")]),
        ]
        .into();
        let maps = canvas::Maps::new();
        let ctx = Context::default();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(700.);
            editor.canvas(ui, &zones, &maps, None);
        });
        assert!(editor.draft == original);
        assert!(editor.draft.layers[0].target.is_none());
    }

    #[test]
    fn gamer_room_disconnected_preview_focus_does_not_shift_other_devices() {
        let mut e = Editor::default();
        e.canvas.focus_target(Output::Product(0x0f1d));
        let target = Output::Product(0x0c08);
        let zones: Zones = [(target, vec![(5, "Backlight")])].into();
        let origins = e.canvas.origins(&e.draft, &zones);
        assert_eq!(origins, BTreeMap::from([(target, [0, 0])]));
    }

    #[test]
    fn gamer_room_shortening_timeline_clamps_playhead() {
        let mut e = Editor::default();
        e.position = e.draft.length - 1;
        e.resize(100);
        assert_eq!(e.position, 99);
        e.draft.validate().unwrap();
    }

    fn track_frame(ctx: &Context, s: &mut Editor, events: Vec<Event>) {
        crate::ui::test_input::frame(ctx, 800., events, |ui| {
            ui.set_width(800.);
            let original = s.draft.clone();
            s.tracks(ui);
            s.record_edit(original, ui.input(|i| i.pointer.primary_down()));
        });
    }
    #[test]
    fn scrubbing_and_dragging_are_local_and_use_the_same_scale() {
        use crate::ui::test_input::{button, drag};
        let mut s = Editor::default();
        s.draft.layers[0].end = 2000;
        let ctx = eframe::egui::Context::default();
        let run = |s: &mut Editor, events| track_frame(&ctx, s, events);
        run(&mut s, vec![]);
        let p = pos2(496., 14.);
        for event in drag(p, pos2(600., 14.), PointerButton::Secondary) {
            run(&mut s, vec![event]);
        }
        for event in crate::ui::test_input::mixed_drag(p, pos2(600., 14.)) {
            run(&mut s, vec![event]);
        }
        assert_eq!(s.position, 0);
        run(
            &mut s,
            vec![
                Event::PointerMoved(p),
                button(p, PointerButton::Primary, true),
            ],
        );
        run(&mut s, vec![button(p, PointerButton::Primary, false)]);
        assert!(s.position.abs_diff(2000) < 100, "{}", s.position);
        let finish = |s: &mut Editor, from: Pos2, to: Pos2| {
            for events in drag_with_release_motion(from, to) {
                run(s, events);
            }
        };
        finish(&mut s, p, pos2(648., 14.));
        assert_eq!(s.position, 3000);
        assert!(s.history.is_empty());
        for event in drag(pos2(300., 48.), pos2(452., 48.), PointerButton::Primary) {
            run(&mut s, vec![event]);
        }
        assert_eq!(
            (s.draft.layers[0].start, s.draft.layers[0].end),
            (1000, 3000)
        );
        finish(&mut s, pos2(452., 48.), pos2(300., 48.));
        assert_eq!((s.draft.layers[0].start, s.draft.layers[0].end), (0, 2000));
        finish(&mut s, pos2(195., 48.), pos2(271., 48.));
        finish(&mut s, pos2(493., 48.), pos2(569., 48.));
        assert_eq!(
            (s.draft.layers[0].start, s.draft.layers[0].end),
            (500, 2500)
        );
        assert_eq!(s.history.len(), 4);
    }
    #[test]
    fn interrupted_slide_keeps_the_last_valid_motion_as_one_undoable_edit() {
        use crate::ui::test_input;
        let ctx = Context::default();
        let mut s = Editor::default();
        s.draft.layers[0].end = 2000;
        let before = s.draft.clone();
        track_frame(&ctx, &mut s, vec![]);
        let [press, held, mut release] = drag_with_release_motion(pos2(300., 48.), pos2(452., 48.));
        track_frame(&ctx, &mut s, press);
        track_frame(&ctx, &mut s, held);
        assert_eq!(s.draft.layers[0].start, 500);
        let valid = s.draft.clone();
        release.insert(0, test_input::key(Key::Escape));
        track_frame(&ctx, &mut s, release);
        assert_eq!(s.draft, valid);
        assert_eq!(s.history.len(), 1);
        let shortcut = |s: &mut Editor, key| {
            let event = Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            };
            test_input::frame(&ctx, 800., vec![event], |ui| s.toolbar(ui));
        };
        shortcut(&mut s, Key::Z);
        assert_eq!(s.draft, before);
        shortcut(&mut s, Key::Y);
        assert_eq!(s.draft, valid);
    }
    #[test]
    fn final_pointer_motion_reorders_only_on_an_uninterrupted_release() {
        let from = pos2(45., 85.);
        let to = pos2(45., 38.);
        for interruption in crate::ui::test_input::interruptions(to)
            .into_iter()
            .chain([vec![]])
        {
            let ctx = Context::default();
            let mut s = Editor::default();
            s.draft.layers.push(Layer::new(Kind::Wave, 2000));
            let before = s.draft.clone();
            track_frame(&ctx, &mut s, vec![]);
            let [press, held, mut release] = drag_with_release_motion(from, to);
            track_frame(&ctx, &mut s, press);
            track_frame(&ctx, &mut s, held);
            assert_eq!(s.draft, before);
            let interrupted = !interruption.is_empty();
            release.push(Event::PointerMoved(from));
            track_frame(
                &ctx,
                &mut s,
                interruption.into_iter().chain(release).collect(),
            );
            assert!(s.moving.is_none());
            if interrupted {
                assert_eq!(s.draft, before);
                assert!(s.history.is_empty());
            } else {
                assert_eq!(s.selected, 0);
                assert_eq!(s.draft.layers[0], before.layers[1]);
                assert_eq!(s.history, [before]);
            }
        }
    }
    #[test]
    fn clips_cannot_be_trimmed_to_zero_or_slid_past_the_loop() {
        let mut layer = Layer::new(Kind::Wave, 2000);
        layer.start = 1000;
        for (mode, delta, start, end) in [
            (Handle::Start, 2000., 1999, 2000),
            (Handle::End, -2000., 1000, 1001),
            (Handle::Slide, -2000., 0, 1000),
            (Handle::Slide, 4000., 3000, 4000),
        ] {
            let mut l = layer.clone();
            Drag {
                source: 0,
                origin_x: 0.,
                start: layer.start,
                end: layer.end,
                mode,
            }
            .apply(&mut l, delta, 4000);
            assert_eq!((l.start, l.end), (start, end));
        }
    }
    #[test]
    fn picked_color_applies_to_the_selected_layer_and_is_undoable() {
        let mut s = Editor::default();
        s.draft.layers[0].kind = Kind::Static;
        let before = s.draft.clone();
        assert!(
            s.colors
                .apply_picked(&mut s.draft.layers[s.selected], [12, 34, 56])
        );
        s.record_edit(before.clone(), false);
        assert_eq!(s.draft.layers[0].gradient(0), [12, 34, 56]);
        assert_eq!(s.history, vec![before]);
        assert!(s.draft.validate().is_ok());
    }

    #[test]
    fn resizing_to_a_short_loop_keeps_even_tiny_layers_editable() {
        let mut s = Editor::default();
        s.draft.layers.push(Layer::new(Kind::Wave, s.draft.length));
        s.draft.layers[1].start = s.draft.length - 1;
        let old = s.draft.clone();
        s.resize(100);
        s.draft.validate().unwrap();
        assert_eq!(s.draft.layers[1].start, 99);
        s.remember(old);
        assert_eq!(s.history.len(), 1);
    }
    const COMMON: &[&str] = &[
        "PROPERTIES",
        "PLAYBACK",
        "Visible",
        "Reset effect",
        "Opacity",
        "Zones",
        "All zones",
        "Start time",
        "End time",
    ];
    const COLOR_GRADIENT: &[&str] = &[
        "COLOR",
        "Color",
        "Shade",
        "Swatches",
        "Eyedropper",
        "Remove",
        "Add color at playhead",
    ];
    const COLOR_SOLID: &[&str] = &["COLOR", "Color", "Shade", "Swatches", "Eyedropper"];
    const COLOR_PAIR: &[&str] = &[
        "COLOR",
        "Color 1",
        "Color 2",
        "Shade",
        "Swatches",
        "Eyedropper",
    ];
    const PLAYBACK_ROWS: &[&str] = &["Duration", "Fit clip", "Playback", "Loop"];
    const TRACKED: &[&str] = &[
        "COLOR",
        "PROPERTIES",
        "PLAYBACK",
        "Visible",
        "Reset effect",
        "Opacity",
        "Reverse",
        "Counterclockwise",
        "Angle",
        "Zones",
        "All zones",
        "Start time",
        "End time",
        "Color",
        "Color 1",
        "Color 2",
        "Shade",
        "Swatches",
        "Eyedropper",
        "Remove",
        "Add color at playhead",
        "Fade duration",
        "Fast",
        "Medium",
        "Slow",
        "Random color",
        "Speed",
        "Width",
        "Split",
        "Pause",
        "Gain",
        "Density",
        "Custom gradient",
        "Duration",
        "Fit clip",
        "Playback",
        "Loop",
        "Region",
        "Presets",
        "Edit region",
        "Blend",
        "Advanced",
        "Preview",
        "Map colors to LEDs",
        "One color",
        "Start Ambient",
        "Left edge",
        "Top edge",
        "Right edge",
        "Bottom edge",
        "Refresh Rate",
        "Brightness",
        "Saturation",
        "Gamma",
        "Smoothing",
        "Ambient colors",
        "Blend Ambient over this timeline",
        "Include Ambient settings when saving the timeline",
        "Screen region",
    ];

    fn panel_frame(target: Option<Kind>, width: f32) -> FullOutput {
        let ctx = Context::default();
        crate::ui::style::configure(&ctx);
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1800.))),
                ..Default::default()
            },
            |ui| {
                ui.set_width(width);
                if let Some(kind) = target {
                    let mut e = Editor::default();
                    let length = e.draft.length;
                    e.draft.layers[0] = Layer::new(kind, length);
                    let mut swatches = Vec::new();
                    let mut studio = crate::ui::studio::State::default();
                    e.properties(
                        ui,
                        &Zones::new(),
                        &canvas::Maps::new(),
                        &mut Palette {
                            mice: &[],
                            swatches: &mut swatches,
                            studio: &mut studio,
                        },
                    );
                } else {
                    crate::ui::studio::ambient_panel_for_test(ui);
                }
            },
        )
    }

    #[test]
    fn translated_effect_headings_fit_at_the_top_of_properties() {
        let saved = Language::current();
        for &language in Language::ALL {
            language.activate();
            let frame = panel_frame(Some(Kind::Wave), 234.);
            let title = crate::i18n::uppercase(effect_label(Kind::Wave));
            let (bounds, clip) = frame
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == title => {
                        Some((t.visual_bounding_rect(), s.clip_rect))
                    }
                    _ => None,
                })
                .expect("Properties heading");
            assert!(
                clip.expand(0.5).contains_rect(bounds),
                "{language:?}: {bounds:?} outside {clip:?}"
            );
        }
        saved.activate();
    }

    #[test]
    fn translated_gradient_values_fit_the_default_properties_panel() {
        let old = Language::current();
        for &language in Language::ALL {
            language.activate();
            let frame = panel_frame(Some(Kind::Gradient), 234.);
            for name in [tr("Shade"), "50", tr("Opacity")] {
                let label = frame.shapes.iter().find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text().trim() == name => {
                        Some((t.visual_bounding_rect(), s.clip_rect))
                    }
                    _ => None,
                });
                let (rect, clip) = label.unwrap_or_else(|| panic!("{language:?} {name:?}"));
                assert!(
                    clip.expand(1.).contains_rect(rect),
                    "{language:?} {name:?} {rect:?} {clip:?}"
                );
            }
        }
        old.activate();
    }

    fn panel_labels(target: Option<Kind>) -> std::collections::BTreeSet<String> {
        let out = panel_frame(target, 300.);
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) if TRACKED.contains(&t.galley.text()) => {
                    Some(t.galley.text().to_owned())
                }
                _ => None,
            })
            .collect()
    }

    const AMBIENT: &[&str] = &[
        "Region",
        "Presets",
        "Edit region",
        "Blend",
        "Advanced",
        "Map colors to LEDs",
        "One color",
        "Start Ambient",
        "Left edge",
        "Top edge",
        "Right edge",
        "Bottom edge",
    ];

    #[test]
    fn right_column_dispatches_one_label_set_per_kind_and_the_ambient_tile() {
        use Kind::*;
        let expected: [(Option<Kind>, &[&[&str]]); 14] = [
            (
                Some(Gradient),
                &[COMMON, COLOR_GRADIENT, &["Reverse"], PLAYBACK_ROWS],
            ),
            (Some(Static), &[COMMON, COLOR_SOLID]),
            (
                Some(Breathing),
                &[COMMON, COLOR_GRADIENT, &["Reverse"], PLAYBACK_ROWS],
            ),
            (
                Some(Spectrum),
                &[COMMON, &["Custom gradient", "Reverse"], PLAYBACK_ROWS],
            ),
            (
                Some(Wave),
                &[
                    COMMON,
                    &[
                        "Custom gradient",
                        "Reverse",
                        "Angle",
                        "Speed",
                        "Width",
                        "Split",
                        "Pause",
                    ],
                    PLAYBACK_ROWS,
                ],
            ),
            (
                Some(Wheel),
                &[
                    COMMON,
                    &["Custom gradient", "Counterclockwise", "Speed"],
                    PLAYBACK_ROWS,
                ],
            ),
            (
                Some(Reactive),
                &[
                    COMMON,
                    COLOR_SOLID,
                    &["Fade duration", "Fast", "Medium", "Slow", "Random color"],
                ],
            ),
            (
                Some(Ripple),
                &[
                    COMMON,
                    COLOR_GRADIENT,
                    &["Reverse", "Speed", "Width"],
                    PLAYBACK_ROWS,
                ],
            ),
            (
                Some(Starlight),
                &[
                    COMMON,
                    COLOR_GRADIENT,
                    &["Reverse", "Density"],
                    PLAYBACK_ROWS,
                ],
            ),
            (
                Some(Fire),
                &[COMMON, COLOR_PAIR, &["Reverse", "Angle"], PLAYBACK_ROWS],
            ),
            (
                Some(Tidal),
                &[
                    COMMON,
                    COLOR_PAIR,
                    &["Reverse", "Angle", "Speed", "Split"],
                    PLAYBACK_ROWS,
                ],
            ),
            (Some(Battery), &[COMMON]),
            (
                Some(Audio),
                &[COMMON, COLOR_PAIR, &["Gain", "Custom gradient"]],
            ),
            (None, &[AMBIENT]),
        ];
        for kind in Kind::ALL {
            assert_eq!(
                expected.iter().filter(|(k, _)| *k == Some(kind)).count(),
                1,
                "{kind:?} must have exactly one dispatch row"
            );
        }
        for (target, groups) in expected {
            let want: std::collections::BTreeSet<String> = groups
                .iter()
                .flat_map(|group| group.iter())
                .map(|s| (*s).to_owned())
                .collect();
            let got = panel_labels(target);
            let missing: Vec<_> = want.difference(&got).collect();
            let extra: Vec<_> = got.difference(&want).collect();
            assert!(
                missing.is_empty() && extra.is_empty(),
                "{target:?}: missing {missing:?} extra {extra:?}"
            );
        }
    }
}

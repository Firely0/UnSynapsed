use super::*;
use crate::panels::{DpiGrid, Field};
use crate::product::StageOptions;

#[derive(Clone, Copy)]
pub(super) struct Ruler {
    min: u16,
    pub(super) max: u16,
    step: u16,
    grid: Option<DpiGrid>,
    xy: bool,
    input_step: u16,
}

impl Ruler {
    pub(super) fn new(pid: u16, limit: u16) -> Self {
        match dpi_specs::field(pid) {
            Some(field) => Self::from_field(field, limit),
            None => Self {
                min: 100,
                max: limit,
                step: 1,
                grid: None,
                xy: true,
                input_step: 1,
            },
        }
    }

    fn from_field(field: &Field, limit: u16) -> Self {
        let min = field.min as u16;
        let max = limit.min(field.max as u16);
        let step = field.step as u16;
        Self {
            min,
            max,
            step,
            grid: field.grid.filter(|_| max > 15000),
            xy: field.xy.unwrap_or(true),
            input_step: field.input_step.unwrap_or(step),
        }
    }

    pub(super) fn for_route(route: &Route) -> Self {
        Self::new(route.id, route.model.max_dpi)
    }

    // Labels, thumb placement and dragging all use the same breakpoints.
    fn ticks(self) -> impl Iterator<Item = (f32, f32)> {
        let middle: &[(f32, f32)] = match self.grid {
            Some(DpiGrid::Standard) => {
                &[(500., 0.15), (1500., 0.30), (10000., 0.45), (15000., 0.70)]
            }
            Some(DpiGrid::Compact) => &[(400., 0.25), (800., 0.375), (1600., 0.50), (10000., 0.75)],
            Some(DpiGrid::Extended) => &[
                (500., 0.15),
                (1000., 0.30),
                (1500., 0.45),
                (10000., 0.60),
                (15000., 0.80),
            ],
            None => &[],
        };
        std::iter::once((self.min as f32, 0.))
            .chain(middle.iter().copied())
            .chain([(self.max as f32, 1.)])
    }

    // Use the reference rail's major-mark spacing even on linear sensors.
    // These are display marks only: the original sensor mapping is unchanged.
    fn display_ticks(self) -> Vec<(u16, f32)> {
        if self.grid.is_some() {
            return self.ticks().map(|(n, f)| (n as u16, f)).collect();
        }
        let mut ticks = vec![(self.min, 0.)];
        for fraction in [0.15, 0.30, 0.45, 0.70] {
            let n = self.dpi_at(fraction);
            if n > ticks.last().unwrap().0 && n < self.max {
                ticks.push((n, self.position(n)));
            }
        }
        ticks.push((self.max, 1.));
        ticks
    }

    // Fine ticks are unlabelled visual marks. Keep the reference rail's
    // exact spacing; the device-specific scale still controls actual DPI.
    fn minor_ticks() -> impl Iterator<Item = f32> {
        (23..40).map(|n| n as f32 / 40.)
    }

    fn position(self, dpi: u16) -> f32 {
        let mut ticks = self.ticks();
        let (mut lo, mut left) = ticks.next().unwrap();
        for (hi, right) in ticks {
            if dpi as f32 <= hi {
                return remap_clamp(dpi as f32, lo..=hi, left..=right);
            }
            (lo, left) = (hi, right);
        }
        1.
    }

    fn quantize(self, dpi: f32, step: u16) -> u16 {
        let step = step as f32;
        let min = self.min as f32;
        (min + ((dpi - min) / step).round() * step).clamp(min, self.max as f32) as u16
    }

    pub(super) fn snap(self, dpi: f32) -> u16 {
        self.quantize(dpi, self.step)
    }

    fn dpi_at(self, f: f32) -> u16 {
        let mut ticks = self.ticks();
        let (mut lo, mut left) = ticks.next().unwrap();
        for (hi, right) in ticks {
            if f <= right {
                return self.snap(remap_clamp(f, left..=right, lo..=hi));
            }
            (lo, left) = (hi, right);
        }
        self.max
    }
}

fn slot(p: &Profile, i: usize) -> usize {
    p.disabled_active.unwrap_or(i)
}

pub(super) fn split(p: &Profile, i: usize) -> bool {
    let [x, y] = p.stages[i];
    x != y || p.split_xy.get(slot(p, i)).copied().unwrap_or(false)
}

fn set_split(p: &mut Profile, i: usize, enabled: bool) {
    let index = slot(p, i);
    if p.split_xy.len() <= index {
        p.split_xy.resize(index + 1, false);
    }
    p.split_xy[index] = enabled;
    if !enabled {
        p.stages[i][1] = p.stages[i][0];
    }
}

fn toggle_stages(p: &mut Profile) {
    let current = p.stages[p.active];
    if p.disabled_stages.is_empty() {
        p.disabled_active = Some(p.active);
        p.disabled_stages = std::mem::replace(&mut p.stages, vec![current]);
        p.active = 0;
    } else {
        p.stages = std::mem::take(&mut p.disabled_stages);
        p.active = p
            .disabled_active
            .take()
            .or_else(|| p.stages.iter().position(|&xy| xy == current))
            .unwrap_or(0);
        p.stages[p.active] = current;
    }
}

fn add_stage(p: &mut Profile) {
    if p.stages.len() < 5 && p.disabled_stages.is_empty() {
        let separate = split(p, p.active);
        let i = p.stages.len();
        p.stages.push(p.stages[p.active]);
        set_split(p, i, separate);
    }
}

fn remove_stage(p: &mut Profile, i: usize) {
    if p.stages.len() <= 1 {
        return;
    }
    p.stages.remove(i);
    if i < p.split_xy.len() {
        p.split_xy.remove(i);
    }
    if p.active >= i {
        p.active = p.active.saturating_sub(1);
    }
}

pub(super) fn options(ui: &mut Ui, p: &mut Profile) {
    if p.disabled_stages.is_empty() {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(p.stages.len() < 5, Button::new(tr("Add stage")))
                .clicked()
            {
                add_stage(p);
            }
            if ui
                .add_enabled(p.stages.len() > 1, Button::new(tr("Remove stage")))
                .clicked()
            {
                remove_stage(p, p.active);
            }
        });
    }
    let mut linked = !split(p, p.active);
    if ui
        .checkbox(&mut linked, tr("Link X and Y for active stage"))
        .changed()
    {
        set_split(p, p.active, !linked);
    }
}

const DPI_ROW_HEIGHT: f32 = 68.;

fn row_height(p: &Profile, i: usize) -> f32 {
    if split(p, i) { 114. } else { DPI_ROW_HEIGHT }
}

pub(super) fn height(p: &Profile) -> f32 {
    191. + (0..p.stages.len()).map(|i| row_height(p, i)).sum::<f32>()
}

#[derive(Clone, Copy)]
struct AxisOptions {
    separate: bool,
    hover: bool,
    editable: bool,
    known: bool,
}

impl AxisOptions {
    fn normal(separate: bool, hover: bool) -> Self {
        Self {
            separate,
            hover,
            editable: true,
            known: true,
        }
    }

    fn live(editable: bool, known: bool) -> Self {
        Self {
            separate: false,
            hover: true,
            editable,
            known,
        }
    }
}

fn axis(
    ui: &mut Ui,
    r: Rect,
    id: (usize, usize),
    value: &mut u16,
    ruler: Ruler,
    options: AxisOptions,
) {
    let AxisOptions {
        separate,
        hover,
        editable,
        known,
    } = options;
    let editable = editable && known && ui.is_enabled();
    let start = r.left_center();
    let field = rect(start, -72., -13., 62., 26.);
    let radius = if ruler.grid.is_some() || separate {
        6.
    } else {
        8.
    };
    let span = (r.left() + radius)..=(r.right() - radius);
    if !known {
        // The caller's fallback is for geometry only, never a measured DPI.
        text(ui, field.center(), Align2::CENTER_CENTER, "—", 14., SOFT);
        paint_ruler(ui, r, span, ruler, None);
        return;
    }
    if editable {
        let response = ui
            .interact(r, ui.id().with(("dpi-slider", id)), Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::PointingHand);
        if (response.is_pointer_button_down_on()
            || response.clicked_by(PointerButton::Primary)
            || response.dragged())
            && let Some(pos) = response.interact_pointer_pos()
        {
            *value = ruler.dpi_at(remap_clamp(pos.x, span.clone(), 0.0..=1.0));
        } else if let Some(n) = focus::adjust(
            &response,
            f32::from(*value),
            f32::from(ruler.min),
            f32::from(ruler.max),
            f32::from(ruler.input_step),
        ) {
            *value = ruler.quantize(n, ruler.input_step);
        }
    }
    let mut input = child(ui, field, ("dpi", id));
    if !editable {
        input.disable();
    }
    input.spacing_mut().interact_size = vec2(48., 24.);
    input.spacing_mut().button_padding = vec2(2., 1.);
    input.visuals_mut().widgets.inactive.weak_bg_fill = PANEL;
    input.visuals_mut().widgets.inactive.bg_stroke = Stroke::NONE;
    let mut read_only = *value;
    let edit_value = if editable {
        &mut *value
    } else {
        &mut read_only
    };
    let edit = input.add_sized(
        vec2(48., 24.),
        DragValue::new(edit_value)
            .range(ruler.min..=ruler.max)
            .clamp_existing_to_range(false)
            .update_while_editing(false)
            .speed(ruler.input_step),
    );
    if editable && edit.changed() {
        *value = ruler.quantize(*value as f32, ruler.input_step);
    }
    if hover || edit.has_focus() {
        border(ui, field, 0, if editable { SOFT } else { EDGE });
        for (up, dy) in [(true, -6.), (false, 6.)] {
            let c = field.right_center() + vec2(-7., dy);
            let button = editable.then(|| {
                hit(
                    ui,
                    Rect::from_center_size(c, vec2(14., 13.)),
                    ("step", id, up),
                )
            });
            let sign = if up { 1. } else { -1. };
            ui.painter().add(Shape::convex_polygon(
                vec![
                    c + vec2(-4., sign * 2.),
                    c + vec2(4., sign * 2.),
                    c - vec2(0., sign * 2.),
                ],
                if !editable {
                    EDGE
                } else if button.as_ref().is_some_and(|button| button.hovered()) {
                    GREEN
                } else {
                    SOFT
                },
                Stroke::NONE,
            ));
            if button.is_some_and(|button| button.clicked()) {
                *value = ruler.quantize(
                    *value as f32 + sign * ruler.input_step as f32,
                    ruler.input_step,
                );
            }
        }
    }
    let thumb = paint_ruler(ui, r, span, ruler, Some(*value));
    if separate {
        text(
            ui,
            thumb,
            Align2::CENTER_CENTER,
            if id.1 == 0 { "X" } else { "Y" },
            10.,
            BLACK,
        );
    }
}

/// One paint path for stage, scalar and live DPI rails. The track thickness,
/// thumb, major marks, fine ticks and labels use the modern reference style.
/// Interaction and the device-specific conversion remain in axis()/Ruler.
fn paint_ruler(
    ui: &Ui,
    r: Rect,
    span: std::ops::RangeInclusive<f32>,
    ruler: Ruler,
    dpi: Option<u16>,
) -> Pos2 {
    let y = r.center().y;
    let thumb = pos2(
        lerp(span.clone(), ruler.position(dpi.unwrap_or(ruler.min))),
        y,
    );
    let track = r.shrink2(vec2(0., 7.));
    ui.painter().rect_filled(track, 0, SELECTED);
    if dpi.is_some() {
        ui.painter()
            .rect_filled(track.with_max_x(thumb.x), 0, GREEN);
    }
    let tick = |f| {
        let x = lerp(span.clone(), f);
        line(ui, pos2(x, y - 8.), pos2(x, y + 8.), SELECTED);
    };
    for f in Ruler::minor_ticks() {
        tick(f);
    }

    for (n, f) in ruler.display_ticks() {
        tick(f);
        let x = lerp(span.clone(), f);
        if r.width() < 245. && f > 0. && f < 1. {
            continue;
        }
        let align = if f == 0. {
            Align2::LEFT_CENTER
        } else if f == 1. {
            Align2::RIGHT_CENTER
        } else {
            Align2::CENTER_CENTER
        };
        text(ui, pos2(x, y + 22.), align, n, 11., INK);
    }
    if dpi.is_some() {
        ui.painter().circle_filled(thumb, 6., GREEN);
    }
    thumb
}

pub(super) fn preference(ui: &mut Ui, field: &Field, dpi: &mut u16) {
    scalar_row(ui, field, dpi, AxisOptions::normal(false, false));
}

pub(super) fn live_preference(
    ui: &mut Ui,
    field: &Field,
    dpi: &mut u16,
    editable: bool,
    known: bool,
) {
    scalar_row(ui, field, dpi, AxisOptions::live(editable, known));
}

fn scalar_row(ui: &mut Ui, field: &Field, dpi: &mut u16, mut options: AxisOptions) {
    let ruler = Ruler::from_field(field, field.max as u16);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.), Sense::hover());
    let track = rect(row.min, 80., 13., (row.width() - 90.).max(70.), 20.);
    options.hover = ui.rect_contains_pointer(row);
    axis(ui, track, (0, 0), dpi, ruler, options);
}

/// A model-only preference has no verified live stage table. Draw the same
/// single DPI row without inventing hardware controls or additional stages.
pub(super) fn model_sensitivity(ui: &mut Ui, field: &Field, dpi: &mut u16, pid: u16) {
    let mut profile = Profile {
        active: 0,
        stages: vec![[*dpi; 2]],
        ..Default::default()
    };
    let mut ruler = Ruler::from_field(field, field.max as u16);
    // This preference stores a single number, not an X/Y pair.
    ruler.xy = false;
    stage_table(
        ui,
        &mut profile,
        ruler,
        (false, false, false, false),
        false,
        pid,
    );
    *dpi = profile.stages[0][0];
}

// Shared catalog geometry: reserve the same action column for live DPI 0.
fn catalog_track(width: f32, ruler: Ruler, stages: bool) -> (f32, f32) {
    let left = if !stages {
        88.
    } else if width < 540. {
        112.
    } else if ruler.grid.is_some() {
        132.
    } else {
        153.
    };
    (left, width - if stages { 84. } else { 48. })
}

fn axis_top_offset(ruler: Ruler, separate: bool) -> f32 {
    match (ruler.grid.is_some(), separate) {
        (true, true) => 23.,
        (true, false) => 19.,
        (false, true) => 29.,
        (false, false) => 24.,
    }
}

pub(super) fn live_stage(ui: &mut Ui, field: &Field, dpi: &mut u16, editable: bool, known: bool) {
    let draw = |ui: &mut Ui, dpi: &mut u16| {
        let ruler = Ruler::from_field(field, field.max as u16);
        let width = ui.available_width().max(330.);
        let (row, _) = ui.allocate_exact_size(vec2(width, DPI_ROW_HEIGHT), Sense::hover());
        // Exactly the same rail bounds and offsets as a catalog stage.
        let (left, right) = catalog_track(width, ruler, true);
        let track = rect(
            row.min,
            left,
            axis_top_offset(ruler, false),
            right - left,
            20.,
        );
        let center = pos2(row.left() + left - 97., track.center().y);
        ui.painter().circle_filled(center, 15., EDGE);
        text(ui, center, Align2::CENTER_CENTER, 0, 14., INK);
        axis(
            ui,
            track,
            (0, 0),
            dpi,
            ruler,
            AxisOptions::live(editable, known),
        );
    };
    if ui.available_width() < 330. {
        ScrollArea::horizontal()
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_min_width(330.);
                draw(ui, dpi);
            });
    } else {
        draw(ui, dpi);
    }
}

fn xy_button(ui: &mut Ui, center: Pos2, i: usize, enabled: bool) -> bool {
    let r = Rect::from_center_size(center, Vec2::splat(32.));
    let res = hit(ui, r, ("split", i));
    let color = if enabled || res.hovered() { GREEN } else { INK };
    ui.painter().rect_filled(r, 5, PANEL);
    border(
        ui,
        r,
        5,
        if enabled || res.hovered() {
            GREEN
        } else {
            EDGE
        },
    );
    for (d, label) in [(-6., "X"), (6., "Y")] {
        text(
            ui,
            center + vec2(d, d),
            Align2::CENTER_CENTER,
            label,
            11.,
            color,
        );
    }
    let d = vec2(9., -9.);
    ui.painter()
        .line_segment([center - d, center + d], Stroke::new(2., color));
    res.on_hover_text(if enabled {
        tr("Disable X-Y")
    } else {
        tr("Enable X-Y")
    })
    .clicked()
}

fn stages_header(ui: &mut Ui, p: &mut Profile, header: CardHeaderSwitch) {
    let before = p.disabled_stages.is_empty();
    let mut on = before;
    header.dynamic(ui, &mut on, tr("Sensitivity"), tr("Sensitivity Stages"));
    if on != before {
        toggle_stages(p);
    }
}

/// Adapt the dedicated profile directly to the shared stage editor.
pub(super) fn profile_fields(ui: &mut Ui, p: &mut Profile, ruler: Ruler, pid: u16) {
    let header = CardHeaderSwitch::reserve(ui, tr("Sensitivity"), Some(tr("Sensitivity Stages")));
    stages_header(ui, p, header);
    ui.label(tr("The number of dots-per-inch (DPI) of mouse movement."));
    stage_table(ui, p, ruler, (true, true, false, true), false, pid);
}

/// Draw the same sensitivity table for native stages and dedicated profiles.
/// Preserve their different storage and confirmation paths in the callers.
fn stage_table(
    ui: &mut Ui,
    p: &mut Profile,
    ruler: Ruler,
    flags: (bool, bool, bool, bool),
    local: bool,
    pid: u16,
) {
    if ui.available_width() < 330. {
        ScrollArea::horizontal()
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_min_width(330.);
                stage_table_body(ui, p, ruler, flags, local, pid);
            });
    } else {
        stage_table_body(ui, p, ruler, flags, local, pid);
    }
}

fn stage_table_body(
    ui: &mut Ui,
    p: &mut Profile,
    ruler: Ruler,
    flags: (bool, bool, bool, bool),
    local: bool,
    pid: u16,
) {
    let (_, resizable, _, header_stages) = flags;
    let width = ui.available_width().max(330.);
    let h = height(p)
        - if resizable { 126. } else { 156. }
        - if resizable && width < 540. { 7. } else { 0. }
        - if header_stages && !local && !p.disabled_stages.is_empty() {
            if width < 540. { 23. } else { 30. }
        } else {
            0.
        };
    let (area, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    rows(ui, area, p, ruler, flags, local, Some(pid));
}

/// Leave room for the stage count and the full translated button label.
/// A switch beside the button can consume most of a narrow card.
fn stage_button(ui: &Ui, area: Rect, left: f32) -> (Rect, f32, &'static str) {
    let label = tr("+ Add stage");
    let width = (text_width(ui, label, 13.) + 20.).max(107.);
    let counter = text_width(ui, "5 / 5", 13.) + 22.;
    let right = area.width() - 20.;
    let (width, label) = if left + counter + width <= right {
        (width, label)
    } else {
        (32., "+")
    };
    let button = rect(area.min, right - width, 2., width, 28.);
    (button, right - width - counter, label)
}

fn rows(
    ui: &mut Ui,
    area: Rect,
    p: &mut Profile,
    ruler: Ruler,
    (stages, resizable, two_way, header_stages): (bool, bool, bool, bool),
    local: bool,
    local_pid: Option<u16>,
) {
    let o = area.min;
    let width = area.width();
    // Catalog cards have less horizontal space than the dedicated editor.
    // Align their labels and stage marker to the card inset, reserving the
    // same independent numeric field and X/Y action space.
    let compact = width < 540.;
    let multi = stages && p.disabled_stages.is_empty();
    let can_edit = stages && resizable;
    if can_edit {
        let switch = !two_way && !header_stages;
        let inset = if compact { 0. } else { 20. };
        let label_x = inset + 32. + HEADER_SWITCH_GAP;
        let after_switch = if switch {
            label_x + text_width(ui, tr("Sensitivity Stages"), 14.) + 8.
        } else {
            0.
        };
        let (r, before_count, add_label) = stage_button(ui, area, after_switch);
        if switch {
            label_at(ui, o, label_x, 16., tr("Sensitivity Stages"));
            let mut next = multi;
            toggle(ui, o + vec2(inset, 7.), "stages", &mut next);
            if next != multi {
                toggle_stages(p);
            }
        }
        if (switch || header_stages) && local {
            let at = o + vec2(after_switch, 16.);
            let right = if p.disabled_stages.is_empty() {
                before_count
            } else {
                width - 20.
            };
            local_pid
                .map(crate::ui::style::FeatureDisclosure::stages)
                .unwrap_or(crate::ui::style::FeatureDisclosure::UNOFFICIAL_SOFTWARE_BETA)
                .show_compact(ui, at, right - after_switch, "software-stages-note");
        }
        if p.disabled_stages.is_empty() {
            let n = p.stages.len();
            text(
                ui,
                r.left_center() - vec2(15., 0.),
                Align2::RIGHT_CENTER,
                format!("{n} / 5"),
                13.,
                SOFT,
            );
            let enabled = n < 5;
            let color = if enabled { GREEN } else { SOFT };
            let mut fill = PANEL;
            if enabled {
                let button = hit(ui, r, "add-stage");
                if button.hovered() {
                    fill = BG;
                }
                if button.on_hover_text(tr("Copy the active stage")).clicked() {
                    add_stage(p);
                }
            }
            ui.painter().rect_filled(r, 4, fill);
            border(ui, r, 4, if enabled { GREEN } else { EDGE });
            text(ui, r.center(), Align2::CENTER_CENTER, add_label, 13., color);
        }
    }

    let top = if can_edit && (!header_stages || p.disabled_stages.is_empty() || local) {
        if compact { 48. } else { 55. }
    } else {
        25.
    };
    let left = if !stages {
        88.
    } else if compact {
        112.
    } else if ruler.grid.is_some() {
        132.
    } else {
        153.
    };
    let (left, right) = if local_pid.is_some() {
        catalog_track(width, ruler, stages)
    } else {
        (
            left,
            (width - if can_edit { 84. } else { 48. })
                .min(left + if ruler.grid.is_some() { 300. } else { 250. }),
        )
    };
    let x = if compact {
        15.
    } else if ruler.grid.is_some() {
        35.
    } else {
        (left - 99.).max(16.)
    };
    label_at(ui, o, left - 62., top - 9., "DPI");
    label_at(ui, o, left, top - 9., ruler.min);
    text(
        ui,
        o + vec2(right, top - 9.),
        Align2::RIGHT_CENTER,
        ruler.max,
        14.,
        INK,
    );
    let mut y = top;
    for i in 0..p.stages.len() {
        let h = row_height(p, i);
        let row = rect(o, 0., y, width, h);
        let hover = ui.rect_contains_pointer(row);
        if hover {
            ui.painter().rect_filled(row, 3, BG);
        }
        let separate = split(p, i);
        let top_offset = axis_top_offset(ruler, separate);
        let center = if local_pid.is_some() {
            pos2(
                row.left() + left - 97.,
                row.top() + top_offset + 10. + if separate { 18.5 } else { 0. },
            )
        } else {
            row.left_center() + vec2(x, 0.)
        };
        if stages {
            let number = Rect::from_center_size(center, Vec2::splat(30.));
            if hit(ui, number, ("stage", i)).clicked() {
                p.active = i;
            }
            let active = p.active == i;
            ui.painter()
                .circle_filled(center, 15., if active { GREEN } else { EDGE });
            text(
                ui,
                if local_pid.is_some() {
                    center
                } else {
                    center + vec2(0., 2.)
                },
                Align2::CENTER_CENTER,
                i + 1,
                14.,
                if active { BLACK } else { INK },
            );
            if active {
                ui.painter()
                    .circle_filled(center - vec2(0., 9.), 3., Color32::RED);
            }
        }
        let track = rect(o, left, y + top_offset, right - left, 20.);
        axis(
            ui,
            track,
            (i, 0),
            &mut p.stages[i][0],
            ruler,
            AxisOptions::normal(separate, hover),
        );
        if separate {
            axis(
                ui,
                track.translate(vec2(0., 37.)),
                (i, 1),
                &mut p.stages[i][1],
                ruler,
                AxisOptions::normal(true, hover),
            );
            if !split(p, i) {
                set_split(p, i, true);
            }
        } else {
            p.stages[i][1] = p.stages[i][0];
        }
        if hover || separate {
            let xy = pos2(track.right() + 26., center.y);
            if (ruler.xy || separate) && xy_button(ui, xy, i, separate) {
                set_split(p, i, !separate);
            }
            if can_edit && p.stages.len() > 1 {
                let del = Rect::from_center_size(xy + vec2(40., 0.), Vec2::splat(28.));
                let response = hit(ui, del, ("remove-stage", i));
                let color = if response.hovered() { GREEN } else { INK };
                border(ui, del, 4, EDGE);
                text(ui, del.center(), Align2::CENTER_CENTER, "−", 18., color);
                if response.on_hover_text(tr("Remove stage")).clicked() {
                    remove_stage(p, i);
                    break;
                }
            }
        }
        y += h;
    }
}

pub(super) fn mode_key() -> String {
    crate::product::preference_key("Performance", "Sensitivity", "Mode")
}

fn basic_field(pid: u16) -> Option<&'static Field> {
    if !crate::catalog::two_way_dpi(pid) {
        return None;
    }
    let p = crate::catalog::PRODUCTS.get(&pid)?;
    crate::panels::for_tab(p.model, "Performance")
        .iter()
        .filter(|g| g.title == "Sensitivity")
        .flat_map(|g| &g.fields)
        .find(|f| f.label == "Basic Sensitivity" && f.kind == "range")
}

fn in_basic(p: &Profile, f: &Field) -> bool {
    p.stages
        .iter()
        .all(|&[x, y]| x == y && (f.min..=f.max).contains(&i32::from(x)))
}

fn select_basic(p: &mut Profile, f: &Field) {
    for stage in &mut p.stages {
        let clamped = stage[0].clamp(f.min as u16, f.max as u16);
        *stage = [clamped; 2];
    }
}

// The hardware report has no separate flag for equal, unlinked axes.
// Keep that editor state while the draft still matches the displayed report.
pub(super) fn catalog(
    ui: &mut Ui,
    pid: u16,
    limit: u16,
    edit: &mut crate::catalog::Value,
    options: &mut StageOptions,
    header: Option<CardHeaderSwitch>,
) {
    use crate::catalog::{Value, can_resize_stages};
    let local = crate::catalog::local_stages(pid) && matches!(edit, Value::Dpi(..));
    let (active, values) = match *edit {
        Value::Dpi(x, y) if local => {
            if let Some((active, table)) = options.local_table(pid) {
                let mut values = table.to_vec();
                let selected = if values[active] == [x, y] {
                    active
                } else {
                    values.iter().position(|v| *v == [x, y]).unwrap_or(active)
                };
                values[selected] = [x, y];
                (selected, values)
            } else {
                (0, vec![[x, y]])
            }
        }
        Value::Dpi(x, y) => (0, vec![[x, y]]),
        Value::Stages { active, count, dpi }
            if (1..=5).contains(&count) && (1..=count).contains(&active) =>
        {
            (usize::from(active - 1), dpi[..count as usize].to_vec())
        }
        _ => return,
    };
    let stages = local || matches!(edit, Value::Stages { .. });
    let resizable = local || stages && can_resize_stages(pid);
    let two_way = basic_field(pid).filter(|_| resizable);
    let id = ui.id().with("sensitivity-draft");
    let mut p = ui
        .data_mut(|data| data.remove_temp::<Profile>(id))
        .filter(|p| p.active == active && p.stages == values)
        .unwrap_or_else(|| {
            let mut p = Profile {
                active,
                stages: values,
                ..Default::default()
            };
            if resizable
                && two_way.is_none()
                && p.stages.len() == 1
                && options.active < options.disabled.len()
                && options.disabled.len() <= 5
                && options
                    .disabled
                    .iter()
                    .flatten()
                    .all(|v| (100..=limit).contains(v))
            {
                p.disabled_stages = options.disabled.clone();
                p.disabled_active = Some(options.active);
            }
            if stages && options.split.len() <= 5 {
                p.split_xy = options.split.clone();
            }
            p
        });
    let stage_header = header.filter(|_| resizable && two_way.is_none());
    if let Some(header) = stage_header {
        stages_header(ui, &mut p, header);
    }
    let mut show_table = true;
    if let Some(field) = two_way {
        // Never clamp a reading just because this panel was opened.
        let basic = options.basic != Some(false) && in_basic(&p, field);
        let mut mode = usize::from(!basic);
        let (r, _) = ui.allocate_exact_size(vec2(204., 36.), Sense::hover());
        segments(
            ui,
            r,
            "sensitivity-mode",
            &[tr("Basic"), tr("Advanced")],
            &mut mode,
        );
        if (mode == 0) != basic {
            options.basic = Some(mode == 0);
            if mode == 0 {
                select_basic(&mut p, field);
            }
        }
        show_table = mode != 0;
        if !show_table {
            let pair = &mut p.stages[p.active];
            preference(ui, field, &mut pair[0]);
            pair[1] = pair[0];
        }
    }
    if show_table {
        stage_table(
            ui,
            &mut p,
            Ruler::new(pid, limit),
            (stages, resizable, two_way.is_some(), stage_header.is_some()),
            local,
            pid,
        );
    }
    if stages {
        options.active = p.disabled_active.unwrap_or(0);
        options.disabled.clone_from(&p.disabled_stages);
        options.split.clone_from(&p.split_xy);
        while options.split.last() == Some(&false) {
            options.split.pop();
        }
        if local {
            let [x, y] = p.stages[p.active];
            *edit = Value::Dpi(x, y);
            if p.stages.len() > 1 {
                options.active = p.active;
                options.local.clone_from(&p.stages);
            } else {
                options.local.clear();
            }
        } else {
            let mut dpi = [[0; 2]; 5];
            dpi[..p.stages.len()].copy_from_slice(&p.stages);
            *edit = Value::Stages {
                active: p.active as u8 + 1,
                count: p.stages.len() as u8,
                dpi,
            };
        }
    } else {
        *edit = Value::Dpi(p.stages[0][0], p.stages[0][1]);
    }
    ui.data_mut(|data| data.insert_temp(id, p));
}

#[cfg(test)]
mod tests;

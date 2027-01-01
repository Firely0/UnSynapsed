//! Shared device-card controls. Keep keyboard access, click-to-type, and
//! pointer dragging on the same scale, including stepped and negative ranges.
use super::*;
use crate::i18n::trf;

// egui reports lost_focus for two passes. A hidden field misses the first,
// and Escape can leave its text waiting for the second. Ignore just that
// stale parse so a fresh accessibility step or drag still works.
fn stale_entry(ui: &Ui) -> bool {
    let key = ui.next_auto_id().with("expired-entry");
    let pass = ui.ctx().cumulative_pass_nr();
    ui.data_mut(|d| d.remove_temp::<u64>(key)) == Some(pass)
}

fn cancelled_entry(response: &Response, widget: Id) -> bool {
    let ctx = &response.ctx;
    let pass = ctx.cumulative_pass_nr();
    let key = widget.with("expired-entry");
    // When the window is unfocused a slider reports the rail's ID even
    // though its inner number field can still own keyboard focus.
    let entry = widget.with("focused-entry");
    if response.has_focus() {
        ctx.data_mut(|d| {
            d.insert_temp(entry, response.id);
            // Allow the next pass to commit ordinary Enter or focus loss.
            d.insert_temp(key, pass + 2);
        });
    }
    if !response.enabled() || ctx.input(edit_cancelled) {
        let id = ctx.data(|d| d.get_temp::<Id>(entry)).unwrap_or(response.id);
        if response.lost_focus() || ctx.memory(|m| m.has_focus(id)) {
            ctx.memory_mut(|m| m.surrender_focus(id));
            ctx.data_mut(|d| d.insert_temp(key, pass + 1));
        }
        return true;
    }
    false
}

/// egui accepts every pointer button and can even clamp disabled fields.
/// Commit only an uninterrupted primary gesture or a non-pointer edit.
/// Return the same decision to callers that save on change or drag release.
fn numeric_edit<T: emath::Numeric>(
    value: &mut T,
    draw: impl FnOnce(&mut Ui, &mut T) -> Response,
) -> impl Widget {
    move |ui: &mut Ui| {
        let mut next = *value;
        // A slider returns its numeric field's ID while that field loses
        // focus, then its rail's ID. Keep one gesture across that transition.
        let id = ui.next_auto_id();
        let mut response = draw(ui, &mut next);
        let primary = primary_pointer_for(&response, id);
        let gesture = response.is_pointer_button_down_on()
            || response.dragged()
            || response.drag_stopped()
            || response.interact_pointer_pos().is_some();
        if cancelled_entry(&response, id)
            || (gesture && !primary)
            || (!gesture && crate::ui::focus::blocked_step(&response))
        {
            use response::Flags;
            response.flags.remove(
                Flags::CHANGED | Flags::DRAGGED | Flags::DRAG_STARTED | Flags::DRAG_STOPPED,
            );
        } else {
            track_back_tab(ui, &response, next != *value);
            *value = next;
        }
        response
    }
}

pub(in crate::ui) fn numeric_drag<T: emath::Numeric>(
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    configure: impl FnOnce(DragValue<'_>) -> DragValue<'_>,
) -> impl Widget {
    numeric_edit(value, |ui, next| {
        // Keep out-of-range readbacks until this field is edited. An idle
        // clamp can look like a write when a neighboring field is stepped.
        let old = *next;
        let id = ui.next_auto_id();
        // Clamp numeric SetValue requests before conversion to the field's
        // storage type. DragValue ignores requests carrying text.
        let numeric_set = ui.input(|i| {
            i.accesskit_action_requests(id, accesskit::Action::SetValue)
                .any(|r| matches!(r.data, Some(accesskit::ActionData::NumericValue(_))))
        });
        let mut field = configure(
            DragValue::new(next)
                .range(range.clone())
                .clamp_existing_to_range(numeric_set),
        );
        if stale_entry(ui) {
            field = field.custom_parser(|_| None);
        }
        let mut response = field.ui(ui);
        // egui applies arrow and accessibility steps after its range check.
        if *next != old {
            let (mut lo, mut hi) = range.into_inner();
            if lo > hi {
                std::mem::swap(&mut lo, &mut hi);
            }
            if !next.to_f64().is_finite() {
                *next = old;
            } else if *next < lo {
                *next = lo;
            } else if *next > hi {
                *next = hi;
            }
            if *next == old {
                response.flags.remove(response::Flags::CHANGED);
            }
        }
        response
    })
}

pub(in crate::ui) fn numeric_slider<T: emath::Numeric>(
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    configure: impl FnOnce(Slider<'_>) -> Slider<'_>,
) -> impl Widget {
    numeric_edit(value, |ui, next| {
        let mut field = configure(Slider::new(next, range).clamping(SliderClamping::Edits));
        if stale_entry(ui) {
            field = field.custom_parser(|_| None);
        }
        // Native sliders read egui's last hover position internally. If
        // the pointer moved again after release, map just this interaction
        // to the release. Leave the events and subsequent widgets alone.
        let delta = ui.input(|i| {
            if !i.pointer.primary_released() || i.pointer.primary_pressed() || edit_cancelled(i) {
                return None;
            }
            Some(i.pointer.interact_pos()? - primary_release(i)?)
        });
        if let Some(delta) = delta.filter(|d| *d != Vec2::ZERO)
            && ui.ctx().drag_stopped_id().is_some()
            && tracking_primary(ui.ctx(), ui.next_auto_id())
        {
            let layer = ui.layer_id();
            let original = ui
                .ctx()
                .layer_transform_to_global(layer)
                .unwrap_or_default();
            let mut corrected = original;
            corrected.translation += delta;
            ui.ctx().set_transform_layer(layer, corrected);
            let response = field.ui(ui);
            ui.ctx().set_transform_layer(layer, original);
            return response;
        }
        field.ui(ui)
    })
}

fn option(
    ui: &mut Ui,
    value: &mut bool,
    label: &str,
    switch: bool,
    accessible_label: &str,
    header_gap: bool,
) -> Response {
    let w = if switch { 32. } else { 20. };
    let gap = if label.is_empty() {
        0.
    } else if header_gap {
        HEADER_SWITCH_GAP
    } else {
        10.
    };
    let reserve = if header_gap && !label.is_empty() {
        take_card_header_space(ui)
    } else {
        0.
    };
    let ink = if header_gap { GREEN } else { INK };
    let text = ui.painter().layout(
        label.to_owned(),
        FontId::proportional(if header_gap { 15. } else { 14. }),
        ink,
        (ui.available_width() - w - gap - reserve).max(1.),
    );
    let size = vec2(text.size().x + w + gap, text.size().y.max(26.));
    let (r, mut response) = ui.allocate_exact_size(size, Sense::click());
    if reserve > 0. {
        card_header_center(ui, r.center().y);
    }
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::Checkbox,
            ui.is_enabled(),
            *value,
            accessible_label,
        )
    });
    if ui.is_rect_visible(r) {
        let left = r.left();
        let center = pos2(left + w / 2., r.center().y);
        let bounds = Rect::from_center_size(center, vec2(w, if switch { 18. } else { 20. }));
        if switch {
            ui.painter()
                .rect_filled(bounds, 9, if *value { GREEN } else { EDGE });
            ui.painter()
                .circle_filled(center + vec2(if *value { 7. } else { -7. }, 0.), 7., PANEL);
            if response.hovered() || response.has_focus() {
                border(ui, bounds, 9, INK);
            }
        } else {
            border(
                ui,
                bounds,
                2,
                if response.hovered() || response.has_focus() || *value {
                    GREEN
                } else {
                    Color32::from_gray(112)
                },
            );
            if *value {
                ui.painter().add(Shape::line(
                    vec![
                        center + vec2(-6., -1.),
                        center + vec2(-2., 4.),
                        center + vec2(6., -5.),
                    ],
                    Stroke::new(2., GREEN),
                ));
            }
        }
        let origin = pos2(bounds.right() + gap, r.center().y - text.size().y / 2.);
        ui.painter().galley(origin, text, ink);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}
pub(in crate::ui) fn field_switch(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    option(ui, value, label, true, label, false)
}
/// A separate heading already displays the setting name.
pub(in crate::ui) fn header_switch(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    option(ui, value, "", true, label, true).on_hover_text(label)
}
/// A clickable, fixed heading with its switch directly before the label.
pub(in crate::ui) fn leading_header_switch(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    option(ui, value, label, true, label, true)
}
/// A matrix cell has its label in a separate row/column heading.
pub(in crate::ui) fn check_mark(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    option(ui, value, "", false, label, false).on_hover_text(label)
}

pub(in crate::ui) fn check_option(
    ui: &mut Ui,
    value: &mut bool,
    label: impl AsRef<str>,
) -> Response {
    let label = label.as_ref();
    option(ui, value, label, false, label, false)
}

/// Exclusive choices use the same font and row spacing as switches. A radio
/// never toggles itself off; the caller remains responsible for the value.
pub(in crate::ui) fn radio_choice(ui: &mut Ui, selected: bool, label: impl AsRef<str>) -> Response {
    let label = label.as_ref();
    let galley = ui.painter().layout(
        label.to_owned(),
        FontId::proportional(14.),
        INK,
        (ui.max_rect().width() - 36.).max(1.),
    );
    let size = vec2(galley.size().x + 36., galley.size().y.max(26.) + 4.);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), selected, label)
    });
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if selected || response.hovered() {
            painter.rect_filled(rect, 5, if selected { SELECTED } else { TILE });
        }
        if response.has_focus() {
            border(ui, rect, 5, GREEN);
        }
        let center = pos2(rect.left() + 13., rect.center().y);
        painter.circle_stroke(
            center,
            8.,
            Stroke::new(1.5, if selected { GREEN } else { SOFT }),
        );
        if selected {
            painter.circle_filled(center, 4., GREEN);
        }
        painter.galley(
            pos2(rect.left() + 28., rect.center().y - galley.size().y * 0.5),
            galley,
            INK,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub(in crate::ui) fn radio_value<T: PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    choice: T,
    label: impl AsRef<str>,
) -> Response {
    let mut response = radio_choice(ui, *value == choice, label);
    if response.clicked() && *value != choice {
        *value = choice;
        response.mark_changed();
    }
    response
}

fn snap(n: i32, lo: i32, hi: i32, step: i32) -> i32 {
    let offset = i64::from(n.clamp(lo, hi)) - i64::from(lo);
    let step = i64::from(step.max(1));
    (i64::from(lo) + ((offset + step / 2) / step) * step).min(i64::from(hi)) as i32
}
pub(in crate::ui) fn amount<T: Copy + Into<i32> + TryFrom<i32>>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    bounds: std::ops::RangeInclusive<T>,
    step: i32,
    unit: &str,
    enabled: bool,
) -> bool {
    scaled_amount(ui, id, value, bounds, step, (unit, 0), enabled)
}

/// Render fixed-point hardware values in their actual display units without
/// converting the stored integer or changing the permitted hardware steps.
pub(in crate::ui) fn scaled_amount<T: Copy + Into<i32> + TryFrom<i32>>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    bounds: std::ops::RangeInclusive<T>,
    step: i32,
    (unit, decimals): (&str, u8),
    enabled: bool,
) -> bool {
    let width = ui.available_width().max(60.);
    let (lo, hi) = ((*bounds.start()).into(), (*bounds.end()).into());
    let compact = compact_numeric_fits(ui, width, lo, hi, unit, decimals);
    let height = if compact { 50. } else { 70. };
    let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    placed_labels(
        ui,
        r,
        id,
        value,
        bounds,
        step,
        (unit, None, decimals),
        enabled,
        compact,
    )
}

fn numeric_text(n: i32, decimals: u8) -> String {
    if decimals == 0 {
        n.to_string()
    } else {
        let n = f64::from(n) / 10_f64.powi(i32::from(decimals));
        format!("{n:.precision$}", precision = usize::from(decimals))
    }
}

pub(in crate::ui) fn numeric_input(text: &str, decimals: u8) -> Option<i32> {
    if decimals == 0 {
        return text.trim().parse().ok();
    }
    let n = text.trim().parse::<f64>().ok()? * 10_f64.powi(i32::from(decimals));
    let n = n.round();
    (n.is_finite() && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&n)).then_some(n as i32)
}

fn scale_label(n: i32, unit: &str, decimals: u8) -> String {
    if unit == " min" && decimals == 0 {
        trf!("{0} min", n)
    } else {
        format!("{}{unit}", numeric_text(n, decimals))
    }
}

fn badge_width(ui: &Ui, lo: i32, hi: i32, unit: &str, decimals: u8) -> f32 {
    let digits = numeric_text(lo, decimals)
        .len()
        .max(numeric_text(hi, decimals).len());
    let display = [lo, hi]
        .into_iter()
        .map(|n| {
            ui.painter()
                .layout_no_wrap(
                    scale_label(n, unit, decimals),
                    FontId::proportional(12.),
                    BLACK,
                )
                .size()
                .x
        })
        .fold(0., f32::max);
    (digits as f32 * 8. + 12.).max(display + 12.).max(26.)
}

/// Use a stable central value badge and put both endpoints on its row.
/// If the translated endpoint labels cannot clear the badge, keep the
/// traditional three-row layout rather than truncating a range.
fn compact_numeric_fits(ui: &Ui, width: f32, lo: i32, hi: i32, unit: &str, decimals: u8) -> bool {
    let label_width = |n| {
        ui.painter()
            .layout_no_wrap(
                scale_label(n, unit, decimals),
                FontId::proportional(14.),
                INK,
            )
            .size()
            .x
    };
    width
        >= badge_width(ui, lo, hi, unit, decimals)
            + 2. * (label_width(lo).max(label_width(hi)) + 8.)
}

// Numeric entry commits only on Enter or focus loss. In particular, typing
// 100 must never commit 1, 10, and finally 100 to a connected device.
#[expect(
    clippy::too_many_arguments,
    reason = "The positioned field shares all parameters with the layout version."
)]
pub(super) fn placed<T: Copy + Into<i32> + TryFrom<i32>>(
    ui: &mut Ui,
    r: Rect,
    id: &str,
    value: &mut T,
    bounds: std::ops::RangeInclusive<T>,
    step: i32,
    unit: &str,
    enabled: bool,
) -> bool {
    placed_labels(
        ui,
        r,
        id,
        value,
        bounds,
        step,
        (unit, None, 0),
        enabled,
        false,
    )
}

/// Five discrete wheel steps, with keyboard and pointer access.
pub(in crate::ui) fn wheel_amount(ui: &mut Ui, level: &mut u8) -> bool {
    labeled_level(
        ui,
        "wheel-force",
        level,
        5,
        [tr("LOW"), tr("MEDIUM"), tr("HIGH")],
    )
}

pub(in crate::ui) fn labeled_level(
    ui: &mut Ui,
    name: &str,
    level: &mut u8,
    max: u8,
    labels: [&str; 3],
) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().max(60.), 70.), Sense::hover());
    // The end labels must clear the middle caption in every language.
    // When the words cannot fit, the rail still shows its numeric endpoints.
    let [lo, mid, hi] = labels.map(|label| {
        ui.painter()
            .layout_no_wrap(label.into(), FontId::proportional(12.), INK)
            .size()
            .x
    });
    let labels = (r.width() >= 2. * lo.max(hi) + mid + 12.).then_some(labels);
    placed_labels(ui, r, name, level, 1..=max, 1, ("", labels, 0), true, false)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Shared positioned slider and scale labels."
)]
fn placed_labels<T: Copy + Into<i32> + TryFrom<i32>>(
    ui: &mut Ui,
    r: Rect,
    id: &str,
    value: &mut T,
    bounds: std::ops::RangeInclusive<T>,
    step: i32,
    (unit, labels, decimals): (&str, Option<[&str; 3]>, u8),
    enabled: bool,
    compact: bool,
) -> bool {
    let (lo, hi) = ((*bounds.start()).into(), (*bounds.end()).into());
    if hi <= lo || step <= 0 || r.width() <= 16. {
        return false;
    }
    let active = enabled && ui.is_enabled();
    let span = (hi as f32) - (lo as f32);
    let start = (*value).into();
    let mut n = start.clamp(lo, hi);
    let mut fraction = (n as f32 - lo as f32) / span;
    let mut changed = rail(
        ui,
        rect(r.min, 0., 26., r.width(), 20.),
        id,
        &mut fraction,
        span / step as f32,
        active,
    );
    if changed {
        n = snap((lo as f32 + fraction * span).round() as i32, lo, hi, step);
    }
    // Compact cards use a fixed value position, independent of the
    // current thumb. Positioned legacy sliders retain their original layout.
    let width = badge_width(ui, lo, hi, unit, decimals).min(r.width());
    let x = if compact {
        r.center().x
    } else {
        r.left() + 8. + (r.width() - 16.) * ((n as f32 - lo as f32) / span)
    };
    let badge = Rect::from_min_size(
        pos2(
            (x - width / 2.).clamp(r.left(), (r.right() - width).max(r.left())),
            r.top(),
        ),
        vec2(width, 22.),
    );
    if let Some(next) = number_badge(ui, badge, id, n, active, (unit, decimals)) {
        n = next;
        changed = true;
    }
    let ink = if active { INK } else { EDGE };
    if let Some([low, medium, high]) = labels {
        for (x, align, label) in [
            (r.left(), Align2::LEFT_CENTER, low),
            (r.center().x, Align2::CENTER_CENTER, medium),
            (r.right(), Align2::RIGHT_CENTER, high),
        ] {
            text(ui, pos2(x, r.top() + 57.), align, label, 12., ink);
        }
    } else {
        for (x, a, n) in [
            (r.left(), Align2::LEFT_CENTER, lo),
            (r.right(), Align2::RIGHT_CENTER, hi),
        ] {
            text(
                ui,
                pos2(x, r.top() + if compact { 11. } else { 57. }),
                a,
                scale_label(n, unit, decimals),
                14.,
                ink,
            );
        }
    }
    if changed && let Ok(next) = T::try_from(snap(n, lo, hi, step)) {
        *value = next;
        true
    } else {
        false
    }
}

// The rail owns Tab and arrow keys. The badge is a pointer target until
// the user clicks it or presses Enter on the rail, so Tab visits it once.
fn number_badge(
    ui: &mut Ui,
    badge: Rect,
    id: &str,
    n: i32,
    active: bool,
    (unit, decimals): (&str, u8),
) -> Option<i32> {
    let rail = ui.id().with(id);
    let badge_id = rail.with("badge");
    let input_id = rail.with("entry");
    let frame = ui.ctx().cumulative_frame_nr();
    let pending = ui.data_mut(|d| d.remove_temp::<(u64, i32, String)>(badge_id));
    ui.painter()
        .rect_filled(badge, 3, if active { GREEN } else { SELECTED });
    if let Some((_, _, mut draft)) =
        pending.filter(|(last, start, _)| active && *start == n && *last + 1 >= frame)
    {
        let mut field = child(ui, badge, badge_id);
        field.spacing_mut().interact_size = badge.size();
        field.visuals_mut().selection.bg_fill = Color32::from_rgb(142, 255, 123);
        field.visuals_mut().selection.stroke = Stroke::new(1., BLACK);
        let response = field.add_sized(
            badge.size(),
            TextEdit::singleline(&mut draft)
                .id(input_id)
                .char_limit(11)
                .frame(Frame::NONE)
                .margin(1.)
                .horizontal_align(Align::Center)
                .vertical_align(Align::Center)
                .text_color(BLACK)
                .font(FontId::proportional(12.)),
        );
        if ui.input(edit_cancelled) {
            if ui.input(|i| i.focused && i.key_pressed(Key::Escape)) {
                ui.memory_mut(|m| m.request_focus(rail));
            }
            return None;
        }
        let enter = ui.input(|i| i.key_pressed(Key::Enter));
        if response.lost_focus() || enter {
            if enter {
                ui.memory_mut(|m| m.request_focus(rail));
            } else if draft == numeric_text(n, decimals) {
                // Tabbing through an untouched fallback value is not an edit.
                return None;
            }
            let next = numeric_input(&draft, decimals);
            track_back_tab(ui, &response, next.is_some_and(|v| v != n));
            return next;
        }
        if response.has_focus() {
            track_back_tab(ui, &response, false);
            ui.data_mut(|d| d.insert_temp(badge_id, (frame, n, draft)));
        }
        return None;
    }
    text(
        ui,
        badge.center(),
        Align2::CENTER_CENTER,
        scale_label(n, unit, decimals),
        12.,
        BLACK,
    );
    if !active {
        return None;
    }
    let r = ui
        .interact(
            badge,
            badge_id,
            Sense::click() - Sense::focusable_noninteractive(),
        )
        .on_hover_cursor(CursorIcon::Text);
    if r.clicked() || (ui.memory(|m| m.has_focus(rail)) && ui.input(|i| i.key_pressed(Key::Enter)))
    {
        let draft = numeric_text(n, decimals);
        let mut state = TextEdit::load_state(ui.ctx(), input_id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(eframe::egui::text::CCursorRange::two(
                eframe::egui::text::CCursor::default(),
                eframe::egui::text::CCursor::new(draft.len()),
            )));
        state.store(ui.ctx(), input_id);
        ui.data_mut(|d| d.insert_temp(badge_id, (frame, n, draft)));
        ui.memory_mut(|m| m.request_focus(input_id));
        ui.ctx().request_repaint();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeric_edits_keep_keyboard_entry_and_protect_disabled_values() {
        use crate::ui::test_input::{button, frame};
        for (slider, key, modifiers, interrupted) in [
            (false, Key::Enter, Modifiers::NONE, false),
            (true, Key::Enter, Modifiers::NONE, false),
            (false, Key::Tab, Modifiers::NONE, false),
            (true, Key::Tab, Modifiers::NONE, false),
            (false, Key::Tab, Modifiers::SHIFT, false),
            (true, Key::Tab, Modifiers::SHIFT, false),
            (false, Key::Escape, Modifiers::NONE, false),
            (true, Key::Escape, Modifiers::NONE, false),
            (false, Key::Enter, Modifiers::NONE, true),
            (true, Key::Enter, Modifiers::NONE, true),
        ] {
            let expected = if interrupted || key == Key::Escape {
                24
            } else {
                73
            };
            let ctx = Context::default();
            let mut commits = vec![];
            let mut draw = |events, enabled, value: &mut u8| {
                let mut result = None;
                frame(&ctx, 340., events, |ui| {
                    let _ = ui.button("Previous");
                    let before = *value;
                    result = Some(if slider {
                        ui.add_enabled(
                            enabled,
                            numeric_slider(value, 0..=100, |s| s.update_while_editing(false)),
                        )
                    } else {
                        ui.add_enabled(
                            enabled,
                            numeric_drag(value, 0..=100, |n| n.update_while_editing(false)),
                        )
                    });
                    if crate::ui::hardware::completed_edit(
                        ui,
                        ui.id().with("field"),
                        before,
                        *value,
                    )
                    .is_some()
                    {
                        commits.push(*value);
                        if modifiers.shift {
                            ui.push_id("other", |ui| assert!(!non_pointer_edit(ui)));
                        }
                    }
                });
                result.unwrap()
            };
            let mut value = 120;
            assert!(!draw(vec![], false, &mut value).changed());
            assert_eq!(value, 120);
            value = 24;
            let rect = draw(vec![], true, &mut value).rect;
            let pos = if slider {
                rect.right_center() - vec2(12., 0.)
            } else {
                rect.center()
            };
            draw(vec![Event::PointerMoved(pos)], true, &mut value);
            for pressed in [true, false] {
                draw(
                    vec![button(pos, PointerButton::Primary, pressed)],
                    true,
                    &mut value,
                );
            }
            draw(vec![], true, &mut value);
            draw(vec![Event::Text("73".into())], true, &mut value);
            assert_eq!(value, 24);
            if interrupted {
                draw(vec![Event::WindowFocused(false)], true, &mut value);
                draw(vec![Event::WindowFocused(true)], true, &mut value);
            }
            let response = draw(
                vec![Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                true,
                &mut value,
            );
            if slider && key == Key::Enter && !interrupted {
                assert_eq!(value, expected);
                // Press the rail immediately, while the number is losing focus.
                let from = rect.left_center() + vec2(20., 0.);
                let to = from + vec2(60., 0.);
                let [hover, press, moved, release] =
                    crate::ui::test_input::drag(from, to, PointerButton::Primary);
                assert!(draw(vec![hover, press], true, &mut value).dragged());
                let start = value;
                assert!(draw(vec![moved], true, &mut value).dragged());
                assert!(
                    draw(vec![release, Event::PointerMoved(from)], true, &mut value).drag_stopped()
                );
                assert!(value > start);
                continue;
            }
            let next = draw(vec![], true, &mut value);
            if key == Key::Escape {
                assert!(!response.changed() && !next.changed());
            }
            assert_eq!(value, expected, "slider={slider}, key={key:?}");
            assert_eq!(commits, if expected == 73 { vec![73] } else { vec![] });
        }
    }

    #[test]
    fn escape_and_focus_loss_cancel_native_and_held_edits() {
        use crate::ui::test_input::{drag, frame};
        let escape = |pressed| Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for slider in [false, true] {
            for (mut cancel, simultaneous) in [
                (vec![escape(true)], false),
                (vec![escape(true)], true),
                (
                    vec![Event::WindowFocused(false), Event::WindowFocused(true)],
                    false,
                ),
            ] {
                let ctx = Context::default();
                let mut value = 20_u8;
                let mut draw = |events| {
                    let mut rect = Rect::NOTHING;
                    let (mut changed, mut stopped, mut completed) = (false, false, false);
                    frame(&ctx, 340., events, |ui| {
                        if ui.ctx().current_pass_index() == 0 {
                            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                            ui.ctx().request_discard("exercise repeated layout");
                        }
                        let before = value;
                        let response = if slider {
                            ui.add(numeric_slider(&mut value, 0..=100, |s| s))
                        } else {
                            ui.add(numeric_drag(&mut value, 0..=100, |n| n))
                        };
                        rect = response.rect;
                        changed |= response.changed();
                        stopped |= response.drag_stopped();
                        completed |= crate::ui::hardware::completed_edit(
                            ui,
                            ui.id().with("edit"),
                            before,
                            value,
                        )
                        .is_some();
                    });
                    (rect, (changed, stopped, completed))
                };
                let from = draw(vec![]).0.left_center() + vec2(15., 0.);
                let to = from + vec2(44., 0.);
                let [hover, press, moved, release] = drag(from, to, PointerButton::Primary);
                draw(vec![hover]);
                draw(vec![press]);
                assert_eq!(draw(vec![moved]).1, (true, false, false));
                if simultaneous {
                    cancel.push(release.clone());
                }
                assert_eq!(draw(cancel).1, (false, false, false));
                if !simultaneous {
                    assert_eq!(draw(vec![release]).1, (false, false, false));
                }
                draw(vec![escape(false)]);
                // The next deliberate gesture still reaches both consumers.
                let [_, _, _, end] = drag(from, to + vec2(20., 0.), PointerButton::Primary)
                    .map(|event| draw(vec![event]).1);
                assert_eq!(end, (false, true, true));
            }
        }
    }

    #[test]
    fn an_unrelated_consumed_shortcut_cannot_commit_an_idle_clamp() {
        use crate::ui::test_input::{frame, key};
        let ctx = Context::default();
        for shortcut in [Key::F1, Key::ArrowUp] {
            frame(&ctx, 340., vec![key(shortcut)], |ui| {
                ui.input_mut(|i| i.consume_key(Modifiers::NONE, shortcut));
                let mut value = 120_u8;
                let before = value;
                // Exercise the completion guard independently of the native
                // fields' default policy for an out-of-range value.
                let response = ui.add(numeric_drag(&mut value, 0..=100, |s| {
                    s.clamp_existing_to_range(true)
                }));
                assert_eq!(value, 100);
                assert!(
                    crate::ui::hardware::completed_edit(ui, response.id, before, value).is_none()
                );
            });
        }
    }

    #[test]
    fn a_numeric_step_does_not_commit_a_neighboring_idle_clamp() {
        use crate::ui::test_input::{activate, frame, key};
        for access in [false, true] {
            let ctx = Context::default();
            ctx.enable_accesskit();
            let mut value = 20_u8;
            let mut draw = |events| {
                let mut id = Id::NULL;
                frame(&ctx, 340., events, |ui| {
                    let field = ui.add(numeric_drag(&mut value, 0..=100, |s| s.speed(1.)));
                    id = field.id;
                    if !access {
                        field.request_focus();
                    }
                    for slider in [false, true] {
                        let mut other = 120_u8;
                        let before = other;
                        let r = if slider {
                            ui.add(numeric_slider(&mut other, 0..=100, |s| s))
                        } else {
                            ui.add(numeric_drag(&mut other, 0..=100, |s| s))
                        };
                        let edit = crate::ui::hardware::completed_edit(ui, r.id, before, other);
                        assert_eq!(edit, None, "access={access}, slider={slider}");
                        assert_eq!(other, before);
                        assert!(!r.changed());
                    }
                });
                id
            };
            draw(vec![]);
            let id = draw(vec![]);
            draw(vec![if access {
                activate(id, accesskit::Action::Increment)
            } else {
                key(Key::ArrowUp)
            }]);
            assert_eq!(value, 21);
        }
    }

    #[test]
    fn only_numeric_accesskit_values_can_replace_an_invalid_readback() {
        use crate::ui::test_input::frame;
        use accesskit::ActionData::{NumericValue, Value};

        let ctx = Context::default();
        ctx.enable_accesskit();
        // A malformed Local API port reads as zero until explicitly edited.
        let mut port = 0_u16;
        let mut draw = |events| {
            let mut result = None;
            frame(&ctx, 340., events, |ui| {
                let r = ui.add(numeric_drag(&mut port, 1..=65535, |field| {
                    field.update_while_editing(false)
                }));
                r.request_focus();
                result = Some((r.id, port, r.changed()));
            });
            result.unwrap()
        };
        draw(vec![]);
        let (id, _, _) = draw(vec![]);
        let mut set = |data| {
            let request = accesskit::ActionRequest {
                action: accesskit::Action::SetValue,
                target_node: id.accesskit_id(),
                target_tree: accesskit::TreeId::ROOT,
                data: Some(data),
            };
            draw(vec![Event::AccessKitActionRequest(request)])
        };
        assert_eq!(set(Value("8123".into())), (id, 0, false));
        assert_eq!(set(NumericValue(-10.)), (id, 1, true));
        assert_eq!(set(NumericValue(70000.)), (id, 65535, true));
        assert_eq!(set(NumericValue(8123.)), (id, 8123, true));
    }

    #[test]
    fn repeated_steps_respect_the_range_without_edits_at_the_edge() {
        use crate::ui::test_input::{activate, frame, key};
        for access in [true, false] {
            let ctx = Context::default();
            ctx.enable_accesskit();
            let mut duration = 110_u32;
            let mut draw = |events| {
                let mut result = None;
                frame(&ctx, 340., events, |ui| {
                    let r = ui.add(numeric_drag(&mut duration, 100..=120, |s| s.speed(10.)));
                    if !access {
                        r.request_focus();
                    }
                    result = Some((r.id, duration, r.changed()));
                });
                result.unwrap()
            };
            draw(vec![]);
            let (id, _, _) = draw(vec![]);
            let (down, up) = if access {
                (
                    activate(id, accesskit::Action::Decrement),
                    activate(id, accesskit::Action::Increment),
                )
            } else {
                (key(Key::ArrowDown), key(Key::ArrowUp))
            };
            assert_eq!(draw(vec![down.clone()]), (id, 100, true));
            assert_eq!(draw(vec![down; 11]), (id, 100, false));
            assert_eq!(draw(vec![up.clone(); 3]), (id, 120, true));
            assert_eq!(draw(vec![up]), (id, 120, false));
            assert_eq!(draw(vec![]), (id, 120, false));
        }
    }

    #[test]
    fn native_numeric_steps_reach_release_based_editors() {
        use crate::ui::test_input::frame;
        for access in [true, false] {
            let ctx = Context::default();
            ctx.enable_accesskit();
            let mut value = 20_u8;
            let mut draw = |events| {
                let mut id = Id::NULL;
                let mut edits = vec![];
                frame(&ctx, 340., events, |ui| {
                    let old = value;
                    let r = ui.add(numeric_drag(&mut value, 0..=100, |field| {
                        field.speed(1.).update_while_editing(false)
                    }));
                    id = r.id;
                    if !access {
                        r.request_focus();
                    }
                    if let Some(before) =
                        crate::ui::hardware::completed_edit(ui, id.with("edit"), old, value)
                    {
                        edits.push((before, value));
                    }
                });
                (id, edits)
            };
            draw(vec![]);
            let (id, _) = draw(vec![]);
            let event = if access {
                crate::ui::test_input::activate(id, accesskit::Action::Increment)
            } else {
                crate::ui::test_input::key(Key::ArrowUp)
            };
            assert_eq!(draw(vec![event]).1, [(20, 21)], "access={access}");
            if access {
                let set = Event::AccessKitActionRequest(accesskit::ActionRequest {
                    action: accesskit::Action::SetValue,
                    target_node: id.accesskit_id(),
                    target_tree: accesskit::TreeId::ROOT,
                    data: Some(accesskit::ActionData::NumericValue(130.)),
                });
                assert_eq!(draw(vec![set]).1, [(21, 100)]);
            }
            assert!(draw(vec![]).1.is_empty());
        }
    }

    #[test]
    fn normal_touch_releases_commit_and_cancelled_touches_do_not() {
        use crate::ui::test_input::{button, frame, touch};
        for (cancel, retouch) in [(false, false), (true, false), (true, true)] {
            let ctx = Context::default();
            let mut value = 20_u8;
            let mut draw = |events| {
                let mut completed = false;
                let mut bounds = Rect::NOTHING;
                frame(&ctx, 340., events, |ui| {
                    let before = value;
                    let res = ui.add(numeric_slider(&mut value, 0..=100, |s| s));
                    bounds = res.rect;
                    completed |= crate::ui::hardware::completed_edit(
                        ui,
                        ui.id().with("held"),
                        before,
                        value,
                    )
                    .is_some()
                        || res.drag_stopped();
                });
                (bounds, completed, value)
            };
            let from = draw(vec![]).0.left_center() + vec2(18., 0.);
            let to = from + vec2(62., 0.);
            draw(vec![
                touch(TouchPhase::Start, from),
                Event::PointerMoved(from),
                button(from, PointerButton::Primary, true),
            ]);
            draw(vec![touch(TouchPhase::Move, to), Event::PointerMoved(to)]);
            // egui-winit sends PointerGone for both, but only End also releases
            // the emulated primary button. A later release is a separate event.
            let release = button(to, PointerButton::Primary, false);
            if cancel {
                let (_, done, last) = draw(vec![touch(TouchPhase::Cancel, to), Event::PointerGone]);
                assert!(!done);
                if retouch {
                    let outside = to + vec2(110., 80.);
                    let (_, done, next) = draw(vec![
                        touch(TouchPhase::Start, outside),
                        Event::PointerMoved(outside),
                        button(outside, PointerButton::Primary, true),
                    ]);
                    assert!(!done && next == last, "a new touch away from the slider");
                    assert!(!draw(vec![button(outside, PointerButton::Primary, false)]).1);
                } else {
                    assert!(!draw(vec![release]).1);
                }
            } else {
                // The passive recording indicator can repaint without the
                // main viewport losing focus or missing a frame of its drag.
                let overlay = ViewportId::from_hash_of("game-take");
                let mut input = RawInput {
                    viewport_id: overlay,
                    focused: false,
                    events: vec![Event::WindowFocused(false)],
                    ..Default::default()
                };
                input.viewports.insert(
                    overlay,
                    ViewportInfo {
                        parent: Some(ViewportId::ROOT),
                        ..Default::default()
                    },
                );
                crate::ui::offscreen_frame(&ctx, input, |_| {});
                assert!(
                    draw(vec![
                        touch(TouchPhase::End, to),
                        release,
                        Event::PointerGone
                    ])
                    .1
                );
            }
        }
    }

    #[test]
    fn native_slider_commits_at_release_even_with_later_motion() {
        use crate::ui::test_input::{drag, frame};
        for vertical in [false, true] {
            let ctx = Context::default();
            let transform = if vertical {
                emath::TSTransform::new(vec2(46., 13.), 1.5)
            } else {
                emath::TSTransform::IDENTITY
            };
            let mut value = 20_u8;
            let mut draw = |events: Vec<Event>| {
                let mut rect = Rect::NOTHING;
                frame(&ctx, 340., events.clone(), |ui| {
                    let layer = ui.layer_id();
                    ctx.set_transform_layer(layer, transform);
                    let prior = ctx.input(|i| (i.pointer.interact_pos(), i.events.clone()));
                    rect = ui
                        .add(numeric_slider(&mut value, 0..=100, |s| {
                            if vertical {
                                s.vertical().show_value(false)
                            } else {
                                s
                            }
                        }))
                        .rect;
                    assert_eq!(
                        ctx.layer_transform_to_global(layer).unwrap_or_default(),
                        transform
                    );
                    assert!(ctx.input(|i| i.raw.events == events
                        && i.pointer.interact_pos() == prior.0
                        && i.events == prior.1));
                    let mut other = 39_u8;
                    ui.add(numeric_slider(&mut other, 0..=100, |s| s));
                    assert_eq!(other, 39);
                });
                (rect, value)
            };
            let r = draw(vec![]).0;
            let (from, end) = if vertical {
                (
                    r.center_bottom() - vec2(0., 20.),
                    r.center_top() + vec2(0., 30.),
                )
            } else {
                (
                    r.left_center() + vec2(20., 0.),
                    r.left_center() + vec2(70., 0.),
                )
            };
            let (from, end) = (transform * from, transform * end);
            let mut finish = |later_motion| {
                let [hover, press, moved, release] = drag(from, end, PointerButton::Primary);
                draw(vec![hover, press]);
                draw(vec![Event::PointerMoved(from.lerp(end, 0.5))]);
                let mut up = vec![moved, release];
                if later_motion {
                    up.push(Event::PointerMoved(from));
                }
                let at_release = draw(up).1;
                assert_eq!(draw(vec![]).1, at_release);
                at_release
            };
            let expected = finish(false);
            assert!((60..=80).contains(&expected));
            assert_eq!(finish(true), expected);
        }
    }

    #[test]
    fn native_slider_requires_a_continuous_primary_drag() {
        use crate::ui::test_input::{button, frame};
        use PointerButton::{Primary, Secondary};
        for (mouse, interrupt) in [(Primary, false), (Primary, true), (Secondary, false)] {
            let ctx = Context::default();
            let mut value = 20_u8;
            let mut draw = |events, enabled| {
                let mut response = None;
                frame(&ctx, 340., events, |ui| {
                    response =
                        Some(ui.add_enabled(enabled, numeric_slider(&mut value, 0..=100, |s| s)));
                });
                (response.unwrap(), value)
            };
            let left = draw(vec![], true).0.rect.left_center();
            let from = left + vec2(20., 0.);
            let to = left + vec2(86., 0.);
            draw(vec![Event::PointerMoved(from)], true);
            let (_, start) = draw(vec![button(from, mouse, true)], true);
            draw(vec![Event::PointerMoved(to)], !interrupt);
            let (end, actual) = draw(vec![button(to, mouse, false)], true);
            if interrupt || mouse == Secondary {
                assert_eq!(actual, start);
                assert!(!end.changed() && !end.drag_stopped());
            } else {
                assert!(actual > start && end.drag_stopped());
            }
        }
    }

    #[test]
    fn shared_radio_rows_select_once_and_respect_disabled_state() {
        use std::cell::Cell;
        let ctx = Context::default();
        let target = Cell::new(Pos2::ZERO);
        let mut picked = 0;
        let mut changes = 0;
        let mut draw = |enabled, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480., 350.))),
                    ..Default::default()
                },
                |ui| {
                    radio_value(ui, &mut picked, 0, "Always On");
                    let row = ui
                        .add_enabled_ui(enabled, |ui| {
                            radio_value(ui, &mut picked, 1, "Smart Switcher")
                        })
                        .inner;
                    target.set(row.rect.center());
                    changes += usize::from(row.changed());
                },
            );
        };
        for enabled in [false, true, true] {
            draw(enabled, vec![]);
            let pos = target.get();
            draw(enabled, vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                draw(
                    enabled,
                    vec![Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    }],
                );
            }
            draw(enabled, vec![]);
        }
        assert_eq!(picked, 1);
        assert_eq!(changes, 1);
    }

    #[test]
    fn inline_fixed_header_switch_is_painted_before_the_label() {
        let ctx = Context::default();
        for label in ["SMART DIMMING", "SMART POLLING RATE SWITCHER"] {
            let mut on = true;
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(520.);
                leading_header_switch(ui, &mut on, label);
            });
            let text = frame
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    Shape::Text(t) if t.galley.text() == label => Some(t),
                    _ => None,
                })
                .expect("header label");
            let toggle = frame
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    Shape::Rect(r)
                        if r.fill == GREEN && (r.rect.size() - vec2(32., 18.)).length() < 0.5 =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .expect("header switch");
            assert!((text.pos.x - toggle.right() - HEADER_SWITCH_GAP).abs() < 0.5);
            assert!(on);
        }
    }

    #[test]
    fn compact_amount_keeps_the_value_and_endpoints_on_one_row() {
        let ctx = Context::default();
        for (width, compact) in [(80., false), (240., true), (520., true)] {
            for mut value in [0, 50, 100] {
                let original = value;
                let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    let mut card =
                        child(ui, rect(Pos2::ZERO, 0., 0., width, 200.), "numeric-layout");
                    assert_eq!(compact_numeric_fits(&card, width, 0, 100, "%", 0), compact);
                    let start = card.cursor().top();
                    assert!(!amount(
                        &mut card,
                        "numeric",
                        &mut value,
                        0..=100,
                        1,
                        "%",
                        true,
                    ));
                    let height = card.cursor().top() - start;
                    assert!(height >= if compact { 50. } else { 70. });
                    assert!(height < if compact { 65. } else { 85. });
                });
                assert_eq!(value, original);
                let find = |label: &str, badge: bool| {
                    let mut matches = frame.shapes.iter().filter_map(|item| match &item.shape {
                        Shape::Text(t) if t.galley.text() == label => {
                            Some(t.visual_bounding_rect())
                        }
                        _ => None,
                    });
                    if badge {
                        matches.next()
                    } else {
                        matches.next_back()
                    }
                    .expect("numeric slider label")
                };
                let (lo, badge, hi) = (
                    find("0%", false),
                    find(&format!("{value}%"), true),
                    find("100%", false),
                );
                if compact {
                    assert!(lo.right() + 4. < badge.left());
                    assert!(badge.right() + 4. < hi.left());
                    assert!((lo.center().y - badge.center().y).abs() < 3.);
                    assert!((hi.center().y - badge.center().y).abs() < 3.);
                    assert!((badge.center().x - width / 2.).abs() < 2.);
                } else {
                    assert!(lo.top() > badge.bottom());
                    assert!(hi.top() > badge.bottom());
                }
            }
        }
    }

    #[test]
    fn typed_values_commit_once_and_escape_discards_an_unfinished_edit() {
        let ctx = Context::default();
        let mut n = 40u8;
        let mut commits = vec![];
        let mut frame = |event: Option<Event>| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events: event.into_iter().collect(),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400., 200.))),
                    ..Default::default()
                },
                |ui| {
                    if placed(
                        ui,
                        Rect::from_min_size(pos2(20., 20.), vec2(300., 70.)),
                        "level",
                        &mut n,
                        0..=100,
                        1,
                        "%",
                        true,
                    ) {
                        commits.push(n)
                    }
                },
            );
        };
        frame(None);
        let key = |key, pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for (x, input, end) in [(142., "100", Key::Enter), (302., "25", Key::Escape)] {
            let pos = pos2(x, 31.);
            frame(Some(Event::PointerMoved(pos)));
            for pressed in [true, false] {
                frame(Some(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }));
            }
            frame(None);
            for digit in input.chars() {
                frame(Some(Event::Text(digit.to_string())))
            }
            frame(Some(key(end, true)));
            frame(Some(key(end, false)));
            frame(None);
        }
        assert_eq!(commits, [100]);
        assert_eq!(n, 100);
    }

    #[test]
    fn compact_numeric_entry_commits_once_and_escape_discards() {
        let ctx = Context::default();
        let mut n = 40u8;
        let mut commits = vec![];
        let mut frame = |event: Option<Event>| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events: event.into_iter().collect(),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400., 200.))),
                    ..Default::default()
                },
                |ui| {
                    let mut card =
                        child(ui, rect(Pos2::ZERO, 20., 20., 300., 120.), "compact-entry");
                    ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                    if amount(&mut card, "level", &mut n, 0..=100, 1, "%", true) {
                        commits.push(n)
                    }
                },
            );
        };
        frame(None);
        let key = |key, pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for (x, input, end) in [
            (170., "", Key::Tab),
            (170., "100", Key::Enter),
            (170., "25", Key::Escape),
        ] {
            let pos = pos2(x, 31.);
            frame(Some(Event::PointerMoved(pos)));
            for pressed in [true, false] {
                frame(Some(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }));
            }
            frame(None);
            for digit in input.chars() {
                frame(Some(Event::Text(digit.to_string())))
            }
            frame(Some(key(end, true)));
            frame(Some(key(end, false)));
            frame(None);
        }
        assert_eq!(commits, [100]);
        assert_eq!(n, 100);
    }

    #[test]
    fn fixed_point_scales_round_trip_without_changing_raw_values() {
        for (lo, hi, decimals) in [(-30, 30, 1), (20, 40, 1), (100, 400, 2)] {
            for raw in lo..=hi {
                assert_eq!(
                    numeric_input(&numeric_text(raw, decimals), decimals),
                    Some(raw)
                );
            }
        }
        assert_eq!(numeric_input("2.35", 2), Some(235));
        assert_eq!(numeric_input("-1.3", 1), Some(-13));
        assert_eq!(numeric_input("NaN", 1), None);
        assert_eq!(numeric_input("inf", 2), None);
        assert_eq!(numeric_input("1.2", 0), None);
    }

    #[test]
    fn fixed_point_slider_renders_units_and_preserves_idle_readback() {
        for width in [180., 520.] {
            let ctx = Context::default();
            let mut raw = 235;
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(width);
                assert!(!scaled_amount(
                    ui,
                    "zoom",
                    &mut raw,
                    100..=400,
                    1,
                    ("×", 2),
                    true,
                ));
            });
            assert_eq!(raw, 235);
            for expected in ["1.00×", "2.35×", "4.00×"] {
                assert!(frame.shapes.iter().any(|item| {
                    matches!(&item.shape, Shape::Text(t) if t.galley.text() == expected)
                }));
            }
        }
    }

    #[test]
    fn card_scale_keeps_integer_steps_and_endpoints() {
        for (lo, hi, step) in [
            (-12, 12, 1),
            (10, 50, 5),
            (50, 80, 1),
            (8, 96, 2),
            (2000, 9000, 100),
        ] {
            for n in (lo..=hi).step_by(step as usize) {
                assert_eq!(snap(n, lo, hi, step), n);
            }
            assert_eq!(snap(i32::MIN, lo, hi, step), lo);
            assert_eq!(snap(i32::MAX, lo, hi, step), hi);
        }
    }
}

//! Shared device-card controls. Keep keyboard access, click-to-type, and
//! pointer dragging on the same scale, including stepped and negative ranges.
use super::*;
use crate::i18n::trf;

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

fn numeric_input(text: &str, decimals: u8) -> Option<i32> {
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
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            ui.memory_mut(|m| m.request_focus(rail));
            return None;
        }
        if response.lost_focus() || ui.input(|i| i.key_pressed(Key::Enter)) {
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                ui.memory_mut(|m| m.request_focus(rail));
            }
            return ui
                .input(|i| i.focused)
                .then(|| numeric_input(&draft, decimals))
                .flatten();
        }
        if response.has_focus() {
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
        for (x, input, end) in [(170., "100", Key::Enter), (170., "25", Key::Escape)] {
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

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
) -> Response {
    let w = if switch { 32. } else { 20. };
    let gap = if label.is_empty() { 0. } else { 10. };
    let text = ui.painter().layout(
        label.to_owned(),
        FontId::proportional(14.),
        INK,
        (ui.available_width() - w - gap).max(48.),
    );
    let size = vec2(text.size().x + w + gap, text.size().y.max(26.));
    let (r, mut response) = ui.allocate_exact_size(size, Sense::click());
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
        let left = if switch { r.right() - w } else { r.left() };
        let center = pos2(left + w / 2., r.center().y);
        let bounds = Rect::from_center_size(center, vec2(w, if switch { 18. } else { 20. }));
        if switch {
            ui.painter()
                .rect_filled(bounds, 9, if *value { GREEN } else { EDGE });
            ui.painter()
                .circle_filled(center + vec2(if *value { 7. } else { -7. }, 0.), 7., PANEL);
            if response.hovered() {
                border(ui, bounds, 9, INK);
            }
        } else {
            border(
                ui,
                bounds,
                2,
                if response.hovered() || *value {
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
        let origin = pos2(
            if switch {
                r.left()
            } else {
                bounds.right() + gap
            },
            r.center().y - text.size().y / 2.,
        );
        ui.painter().galley(origin, text, INK);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}
pub(in crate::ui) fn field_switch(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    option(ui, value, label, true, label)
}
/// A separate heading already displays the setting name.
pub(in crate::ui) fn header_switch(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    option(ui, value, "", true, label).on_hover_text(label)
}
pub(in crate::ui) fn check_option(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    option(ui, value, label, false, label)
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
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().max(60.), 70.), Sense::hover());
    placed(ui, r, id, value, bounds, step, unit, enabled)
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
    placed_labels(ui, r, id, value, bounds, step, (unit, None), enabled)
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
    placed_labels(ui, r, name, level, 1..=max, 1, ("", labels), true)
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
    (unit, labels): (&str, Option<[&str; 3]>),
    enabled: bool,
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
    // Clamp the value field to the card while leaving the thumb at the endpoint.
    let width = ((lo.to_string().len().max(hi.to_string().len()) as f32 * 8.) + 12.)
        .max(26.)
        .min(r.width());
    let x = r.left() + 8. + (r.width() - 16.) * ((n as f32 - lo as f32) / span);
    let badge = Rect::from_min_size(
        pos2(
            (x - width / 2.).clamp(r.left(), (r.right() - width).max(r.left())),
            r.top(),
        ),
        vec2(width, 22.),
    );
    if let Some(next) = number_badge(ui, badge, id, n, active) {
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
                pos2(x, r.top() + 57.),
                a,
                if unit == " min" {
                    trf!("{0} min", n)
                } else {
                    format!("{n}{unit}")
                },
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
fn number_badge(ui: &mut Ui, badge: Rect, id: &str, n: i32, active: bool) -> Option<i32> {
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
                .then(|| draft.trim().parse().ok())
                .flatten();
        }
        if response.has_focus() {
            ui.data_mut(|d| d.insert_temp(badge_id, (frame, n, draft)));
        }
        return None;
    }
    text(ui, badge.center(), Align2::CENTER_CENTER, n, 12., BLACK);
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
        let draft = n.to_string();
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

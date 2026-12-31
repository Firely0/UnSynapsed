//! Shared, responsive channel dashboard for lighting and fan controllers.
//! Layout only: channel identities and hardware state belong to the caller.
use super::*;

fn columns(width: f32, count: usize, max: usize, min_width: f32, gap: f32) -> usize {
    let fits = ((width + gap) / (min_width + gap)).floor().max(1.) as usize;
    let limit = fits.min(max).min(count).max(1);
    // Balance rows instead of leaving a single channel on a final row.
    count.div_ceil(count.div_ceil(limit).max(1)).max(1)
}

pub(super) fn channels<T: Copy>(
    ui: &mut Ui,
    items: &[T],
    max: usize,
    min_width: f32,
    gap: f32,
    mut show: impl FnMut(&mut Ui, T),
) {
    if items.is_empty() {
        return;
    }
    let full = ui.available_width();
    let cols = columns(full, items.len(), max, min_width, gap);
    let width = ((full - gap * (cols - 1) as f32) / cols as f32).max(1.);
    for row in items.chunks(cols) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &item in row {
                ui.vertical(|ui| {
                    ui.set_width(width);
                    show(ui, item);
                });
            }
        });
    }
}

// Use the same inset surface for wiring previews and selectable fan channels.
pub(super) fn surface(ui: &Ui, rect: Rect, selected: bool, hovered: bool) {
    ui.painter()
        .rect_filled(rect, 5., if hovered { Color32::from_gray(44) } else { BG });
    ui.painter().rect_stroke(
        rect,
        5.,
        Stroke::new(1., if selected { GREEN } else { EDGE }),
        StrokeKind::Inside,
    );
}

pub(super) fn tile(ui: &mut Ui, title: &str, detail: &str, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 58.), Sense::click());
    surface(
        ui,
        rect,
        selected || response.has_focus(),
        response.hovered(),
    );
    if selected {
        ui.painter().rect_filled(
            Rect::from_min_size(
                rect.left_top() + vec2(5., 9.),
                vec2(3., rect.height() - 18.),
            ),
            2.,
            GREEN,
        );
    }
    for (label, y, color, size) in [
        (title, 10., if selected { GREEN } else { INK }, 14.),
        (detail, 32., SOFT, 12.),
    ] {
        let galley = input_line(ui, label, size, rect.width() - 24., color);
        ui.painter()
            .galley(rect.left_top() + vec2(13., y), galley, color);
    }
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            title,
        )
    });
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("{title}\n{detail}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_balance_rows_and_keep_narrow_layouts_usable() {
        for (width, count, max, min, gap, expected) in [
            (1060., 6, 2, 410., CARD_COLUMN_GAP, 2),
            (880., 3, 2, 410., CARD_COLUMN_GAP, 2),
            (520., 6, 2, 410., CARD_COLUMN_GAP, 1),
            (712., 8, 4, 125., 8., 4),
            (472., 8, 4, 125., 8., 3),
            (274., 8, 4, 125., 8., 2),
            (120., 8, 4, 125., 8., 1),
        ] {
            assert_eq!(columns(width, count, max, min, gap), expected);
        }
    }

    #[test]
    fn channel_tiles_have_equal_width_and_fit_the_dashboard() {
        for width in [320., 760.] {
            let ctx = Context::default();
            let mut bounds = Vec::new();
            let _ = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000., 900.))),
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(width);
                    channels(ui, &[1, 2, 3, 4, 5, 6, 7, 8], 4, 125., 8., |ui, i| {
                        bounds.push(tile(ui, &trf!("Fan {0}", i), tr("Preset"), i == 1).rect);
                    });
                },
            );
            assert_eq!(bounds.len(), 8);
            assert!(
                bounds
                    .iter()
                    .all(|r| (r.width() - bounds[0].width()).abs() < 1.)
            );
            assert!(
                bounds
                    .iter()
                    .all(|r| r.right() <= bounds[0].left() + width + 1.)
            );
        }
    }
}

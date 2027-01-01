use super::*;
use crate::i18n::trf;
pub(in crate::ui) fn frequency_chart(ui: &mut Ui, bands: &[(&str, i32, i32)], gains: &mut [i32]) {
    if bands.is_empty() || bands.len() != gains.len() {
        return;
    }
    let (b, _) = ui.allocate_exact_size(vec2(ui.available_width(), 238.), Sense::hover());
    let chart = b.shrink2(vec2(0., 36.));
    let width = chart.width() / bands.len() as f32;
    let max = bands
        .iter()
        // Old profiles can have a wider range than a newly verified
        // hardware limit. Keep their dots in view without editing them.
        .zip(gains.iter())
        .map(|(field, value)| field.2.max(-field.1).max(value.saturating_abs()))
        .max()
        .unwrap_or(1) as f32;
    for i in 0..=6 {
        let y = chart.top() + chart.height() * i as f32 / 6.;
        ui.painter().hline(
            chart.x_range(),
            y,
            Stroke::new(1., if i == 3 { EDGE } else { BG }),
        );
    }
    for (i, f) in bands.iter().enumerate() {
        let x = chart.left() + width * (i as f32 + 0.5);
        let res = ui
            .interact(
                Rect::from_center_size(
                    pos2(x, b.center().y),
                    vec2(width - 3., chart.height() + 18.),
                ),
                ui.id().with(("frequency", f.0)),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(CursorIcon::ResizeVertical);
        let primary = primary_pointer(&res);
        let val = if !res.enabled() {
            gains[i]
        } else if primary && res.double_clicked() {
            0
        } else if primary && let Some(point) = edit_position(&res) {
            let offset = (chart.center().y - point.y) * 2. / chart.height();
            ((offset * max).round() as i32).clamp(f.1, f.2)
        } else {
            let delta = crate::ui::focus::band_step(&res);
            if delta == 0 {
                gains[i]
            } else {
                gains[i].saturating_add(delta).clamp(f.1, f.2)
            }
        };
        gains[i] = val;
        let y = chart.center().y - chart.height() * (val as f32) / (2. * max);
        let dot = pos2(x, y);
        ui.painter()
            .vline(x, chart.y_range(), Stroke::new(4., SELECTED));
        ui.painter().circle_filled(
            dot,
            7.,
            if res.hovered() || res.dragged() || res.has_focus() {
                INK
            } else {
                GREEN
            },
        );
        let label = if width < 45. {
            f.0.trim_end_matches("Hz")
        } else {
            f.0
        };
        text(
            ui,
            pos2(x, b.top() + 14.),
            Align2::CENTER_CENTER,
            label,
            11.,
            INK,
        );
        text(
            ui,
            pos2(x, b.bottom() - 13.),
            Align2::CENTER_CENTER,
            format!("{val:+}"),
            12.,
            if val == 0 { SOFT } else { GREEN },
        );
        res.on_hover_text(trf!(
            "{0}   {1} dB · Double-click to reset",
            f.0,
            format_args!("{val:+}")
        ));
    }
}

#[test]
fn only_primary_pointer_input_edits_equalizer_bands() {
    use crate::ui::test_input;
    let chart = |ui: &mut Ui, gains: &mut [i32; 2]| {
        frequency_chart(ui, &[("100Hz", -9, 9), ("1kHz", -9, 9)], gains);
    };
    test_input::assert_primary_drag([0, 0], 7., vec2(0., -50.), chart);

    test_input::assert_disabled_drag_expires([0, 0], 7., vec2(0., -50.), chart);
}

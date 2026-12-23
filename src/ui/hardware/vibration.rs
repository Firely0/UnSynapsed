use super::*;
use crate::catalog::vibration::Profile;
use eframe::egui;

pub(super) fn editor(ui: &mut Ui, pid: u16, p: &mut Profile) {
    let id = ui.id().with("audio-band");
    let mut base = ui
        .data(|d| d.get_temp::<Profile>(id))
        .unwrap_or(Profile::Balanced);
    ui.horizontal_wrapped(|ui| {
        for preset in Profile::PRESETS {
            if ui
                .selectable_label(*p == preset, tr(preset.name()))
                .clicked()
            {
                *p = preset;
            }
        }
        if pid == 0x59f {
            ui.selectable_value(p, Profile::StoredCustom, tr("Custom"));
            return;
        }
        let custom = matches!(p, Profile::Custom { .. });
        if ui.selectable_label(custom, tr("Custom")).clicked() && !custom {
            base = *p;
            *p = base.customize();
        }
    });
    let Profile::Custom { upper, gain } = p else {
        return;
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Customize from"));
        egui::ComboBox::from_id_salt("base")
            .selected_text(tr(base.name()))
            .show_ui(ui, |ui| {
                for option in Profile::PRESETS {
                    if ui
                        .selectable_value(&mut base, option, tr(option.name()))
                        .changed()
                    {
                        let Profile::Custom { upper: v, gain: g } = option.customize() else {
                            return;
                        };
                        (*upper, *gain) = (v, g);
                    }
                }
            });
        if command(ui, tr("Reset")).clicked()
            && let Profile::Custom { upper: v, gain: g } = base.customize()
        {
            (*upper, *gain) = (v, g);
        }
    });
    ui.data_mut(|d| d.insert_temp(id, base));
    ui.add_space(8.);
    let (b, r) = ui.allocate_exact_size(vec2(ui.available_width(), 116.), Sense::click_and_drag());
    if (r.dragged() || r.clicked())
        && let Some(pos) = r.interact_pointer_pos()
    {
        *upper = (20. + 180. * ((pos.x - b.left()) / b.width()).clamp(0., 1.)).round() as u8;
        *gain = (100. * ((b.bottom() - pos.y) / b.height()).clamp(0., 1.)).round() as u8;
    }
    let painter = ui.painter();
    painter.rect_filled(b, 3., egui::Color32::from_gray(21));
    let pt = |x: f32, y: f32| b.left_bottom() + vec2(b.width() * x, -b.height() * y);
    for i in 0..=4 {
        let f = i as f32 / 4.;
        for (from, to) in [(pt(0., f), pt(1., f)), (pt(f, 0.), pt(f, 1.))] {
            painter.line_segment([from, to], (1., egui::Color32::from_gray(46)));
        }
    }
    let at = pt((f32::from(*upper) - 20.) / 180., f32::from(*gain) / 100.);
    let green = egui::Color32::from_rgb(68, 214, 44);
    painter.rect_filled(
        egui::Rect::from_two_pos(b.left_bottom(), at),
        0.,
        green.gamma_multiply(0.24),
    );
    painter.line_segment([b.left_top() + vec2(0., at.y - b.top()), at], (2., green));
    painter.line_segment([at, egui::pos2(at.x, b.bottom())], (2., green));
    painter.circle_filled(at, 5., green);
    ui.add_space(8.);
    ui.label(tr("Upper frequency"));
    amount(ui, "upper", upper, 20..=200, 1, " Hz", true);
    ui.label(tr("Gain"));
    amount(ui, "band gain", gain, 0..=100, 1, "%", true);
}

//! Editors share the profile and release-to-write path with other controls.
//! Selecting a graph point only changes UI focus and never queues a write.
use super::*;
use crate::catalog::dsp::{Band, Curve, Field, Filter, Preset, Presets, ROOMS, Setting};
use eframe::egui;

fn level<T: Copy + Into<i32> + TryFrom<i32>>(
    ui: &mut Ui,
    name: &str,
    n: &mut T,
    range: std::ops::RangeInclusive<T>,
    unit: &str,
) {
    ui.label(name);
    amount(ui, name, n, range, 1, unit, true);
}
fn decimal(ui: &mut Ui, name: &str, v: &mut f64, lo: f64, hi: f64, unit: &str) {
    ui.horizontal(|ui| {
        ui.label(name);
        ui.add(numeric_drag(v, lo..=hi, |field| {
            field
                .speed(0.1)
                .fixed_decimals(1)
                .suffix(unit)
                .update_while_editing(false)
        }));
    });
}
fn dial(ui: &mut Ui, value: &mut bool, one: &str, two: &str) {
    if let Some(i) = option_strip(ui, &[one, two], usize::from(*value)) {
        *value = i == 1;
    }
}
pub(super) fn editor(
    ui: &mut Ui,
    pid: u16,
    f: Field,
    s: &mut Setting,
    banks: &Presets,
    header: Option<CardHeaderSwitch>,
) {
    let before = *s;
    match s {
        Setting::HeadphoneDial(v) => {
            if pid == 0x5a6 {
                let mut mic = !*v;
                dial(
                    ui,
                    &mut mic,
                    tr("Headphone Volume"),
                    tr("Microphone Volume"),
                );
                *v = !mic;
            } else {
                dial(ui, v, tr("Mic Gain"), tr("Headphone Volume"));
            }
        }
        Setting::Switch(v) if f == Field::Multi => {
            dial(ui, v, tr("Mic Mute / Unmute"), tr("Multi-Function"))
        }
        Setting::Switch(v) => {
            master_switch(ui, header, v, tr("Enabled"));
        }
        Setting::DeEsser(v) => {
            let id = ui.id().with("de-esser");
            let mut on = *v > 0;
            if on {
                ui.data_mut(|d| d.insert_temp(id, *v));
            }
            if master_switch(ui, header, &mut on, tr("Enabled")).changed() {
                *v = if on {
                    ui.data_mut(|d| d.get_temp(id)).unwrap_or(50)
                } else {
                    0
                };
            }
            if on {
                level(ui, tr("Level"), v, 0..=100, "%");
            }
        }
        Setting::Gate(g) => {
            master_switch(ui, header, &mut g.enabled, tr("Enabled"));
            ui.add_enabled_ui(g.enabled, |ui| {
                level(ui, tr("Threshold"), &mut g.threshold, -120..=0, " dB");
                level(ui, tr("Attack"), &mut g.attack, 0..=200, " ms");
                level(ui, tr("Hold time"), &mut g.hold, 0..=100, " ms");
                level(ui, tr("Release time"), &mut g.release, 1..=5000, " ms");
                let mut decay = f64::from(g.decay) / 10.;
                decimal(ui, tr("Decay"), &mut decay, -120., 0., " dB");
                g.decay = (decay * 10.).round() as i16;
            });
        }
        Setting::Compressor(c) => {
            master_switch(ui, header, &mut c.enabled, tr("Enabled"));
            ui.add_enabled_ui(c.enabled, |ui| {
                level(ui, tr("Threshold"), &mut c.threshold, -60..=0, " dB");
                ui.label(tr("Ratio"));
                let mut ratio = c.ratio / 10;
                if amount(ui, "Ratio", &mut ratio, 1..=100, 1, ":1", true) {
                    c.ratio = ratio * 10;
                }
                level(ui, tr("Attack"), &mut c.attack, 0..=200, " ms");
                level(ui, tr("Release time"), &mut c.release, 1..=5000, " ms");
            });
        }
        Setting::Suppression { enabled, level: n } => {
            master_switch(ui, header, enabled, tr("Enabled"));
            ui.add_enabled_ui(*enabled, |ui| level(ui, tr("Amount"), n, 0..=100, "%"));
        }
        Setting::Reverb {
            enabled,
            room,
            level: n,
        } => {
            master_switch(ui, header, enabled, tr("Enabled"));
            ui.add_enabled_ui(*enabled, |ui| {
                ui.label(tr("Room Size"));
                if let Some(i) = option_strip(ui, &ROOMS.map(tr), *room as usize) {
                    *room = i as u8;
                }
                level(ui, tr("Intensity"), n, 0..=100, "%");
            });
        }
        Setting::Eq(c) => equalizer(ui, c, banks),
    }
    if !f.accepts(pid, *s) {
        *s = before;
    }
}
// Use the shared segment renderer at the full card width.
fn eq_strip(ui: &mut Ui, id: &str, names: &[&str], selected: usize) -> Option<usize> {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::hover());
    let mut index = selected;
    segment_click(ui, rect, id, names, &mut index, |_| true).filter(|&i| i != selected)
}
fn equalizer(ui: &mut Ui, v: &mut Curve, banks: &Presets) {
    let id = ui.id().with("parametric");
    ui.horizontal_wrapped(|ui| {
        ComboBox::from_id_salt(id.with("preset"))
            .selected_text(tr(v.preset.name()))
            .width(ui.available_width().min(170.))
            .show_ui(ui, |ui| {
                for p in Preset::ALL {
                    if ui.selectable_label(p == v.preset, tr(p.name())).clicked() && p != v.preset {
                        let mut next = banks.selected(p);
                        next.bass = v.bass;
                        next.exciter = v.exciter;
                        *v = next;
                    }
                }
            });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if command(ui, tr("Reset preset")).clicked() {
                let next = Curve::new(v.preset);
                v.bands = next.bands;
                v.cutoff = next.cutoff;
            }
        });
    });
    let mut index = ui.data_mut(|d| d.get_temp::<usize>(id)).unwrap_or(0).min(7);
    graph(ui, v, &mut index);
    if let Some(i) = eq_strip(
        ui,
        "bands",
        &["1", "2", "3", "4", "5", "6", "7", "8"],
        index,
    ) {
        index = i;
    }
    ui.data_mut(|d| d.insert_temp(id, index));
    band_editor(ui, id, index, &mut v.bands[index]);
    ui.add_space(8.);
    let effects = [
        (tr("Vocal Bass"), &mut v.bass),
        (tr("Vocal Exciter"), &mut v.exciter),
    ];
    if ui.available_width() >= 360. {
        ui.columns(2, |cols| {
            for (col, (name, effect)) in cols.iter_mut().zip(effects) {
                field_switch(col, &mut effect.on, name);
                if effect.on {
                    amount(col, name, &mut effect.level, 0..=100, 1, "%", true);
                }
            }
        });
    } else {
        for (name, effect) in effects {
            field_switch(ui, &mut effect.on, name);
            if effect.on {
                amount(ui, name, &mut effect.level, 0..=100, 1, "%", true);
            }
        }
    }
    let choices = [0, 40, 80, 160];
    ui.label(tr("High Pass Filter"));
    if let Some(i) = eq_strip(
        ui,
        "cutoff",
        &[tr("Off"), "40 Hz", "80 Hz", "160 Hz"],
        choices.iter().position(|n| *n == v.cutoff).unwrap_or(0),
    ) {
        v.cutoff = choices[i];
    }
}

// Keep the selected band's filter and numeric controls in a single responsive
// row. IDs are band-specific so a focused numeric edit cannot migrate to a
// different band when the graph or selector changes focus.
fn band_editor(ui: &mut Ui, id: Id, index: usize, b: &mut Band) {
    egui::Frame::new()
        .fill(BG)
        .stroke(Stroke::new(1., Color32::from_gray(62)))
        .corner_radius(6)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(12., 8.);
            ui.push_id(id.with(index), |ui| {
                let mut q = f64::from(b.q) / 10.;
                let mut g = f64::from(b.gain) / 10.;
                let mut field = |ui: &mut Ui, field: usize| {
                    let width = ui.available_width();
                    ui.spacing_mut().interact_size.y = 32.;
                    if field == 0 {
                        ui.allocate_ui_with_layout(
                            vec2(width, 28.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                field_switch(ui, &mut b.on, &trf!("Band {0}", index + 1));
                            },
                        );
                        ComboBox::from_id_salt("shape")
                            .selected_text(tr(b.filter.name()))
                            .width((width - 24.).max(1.))
                            .truncate()
                            .show_ui(ui, |ui| {
                                for k in Filter::ALL {
                                    ui.selectable_value(&mut b.filter, k, tr(k.name()));
                                }
                            })
                            .response
                            .on_hover_text(tr(b.filter.name()));
                        return;
                    }
                    let name = match field {
                        1 => tr("Frequency"),
                        2 => "Q",
                        _ => tr("Gain"),
                    };
                    let enabled = b.on
                        && (field != 3 || !matches!(b.filter, Filter::HighPass | Filter::LowPass));
                    ui.add_enabled_ui(enabled, |ui| {
                        ui.allocate_ui_with_layout(
                            vec2(width, 28.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(Label::new(name).truncate()).on_hover_text(name);
                            },
                        );
                        let size = [width, 32.];
                        match field {
                            1 => ui.add_sized(
                                size,
                                numeric_drag(&mut b.frequency, 20..=20000, |drag| {
                                    drag.suffix(" Hz").update_while_editing(false)
                                }),
                            ),
                            2 => ui.add_sized(
                                size,
                                numeric_drag(&mut q, 0.3..=15., |drag| {
                                    drag.speed(0.1)
                                        .fixed_decimals(1)
                                        .update_while_editing(false)
                                }),
                            ),
                            _ => ui.add_sized(
                                size,
                                numeric_drag(&mut g, -12.0..=12.0, |drag| {
                                    drag.speed(0.1)
                                        .fixed_decimals(1)
                                        .suffix(" dB")
                                        .update_while_editing(false)
                                }),
                            ),
                        };
                    });
                };
                if ui.available_width() >= 660. {
                    ui.columns(4, |cols| {
                        for (i, col) in cols.iter_mut().enumerate() {
                            field(col, i);
                        }
                    });
                } else if ui.available_width() >= 360. {
                    for row in 0..2 {
                        ui.columns(2, |cols| {
                            for (i, col) in cols.iter_mut().enumerate() {
                                field(col, row * 2 + i);
                            }
                        });
                    }
                } else {
                    for i in 0..4 {
                        field(ui, i);
                    }
                }
                b.q = (q * 10.).round() as u8;
                b.gain = (g * 10.).round() as i8;
            });
        });
}

// Magnitude preview at a 48 kHz sample rate. Evaluate the prewarped
// biquad transfer functions in the W3C Audio EQ Cookbook in decibels.
fn contribution(b: Band, hz: f64) -> f64 {
    let warp = |h: f64| (h * std::f64::consts::PI / 48000.).tan();
    let f = warp(hz) / warp(f64::from(b.frequency));
    let s = f * f;
    let r = (f * 10. / f64::from(b.q)).powi(2);
    let base = (1. - s).powi(2);
    let a = 10_f64.powf(f64::from(b.gain) / 400.);
    let shelf = ((a - s).powi(2) + a * r) / ((1. - a * s).powi(2) + a * r);
    10. * match b.filter {
        Filter::HighPass => s * s / (base + r),
        Filter::LowPass => 1. / (base + r),
        Filter::LowShelf => a * a * shelf,
        Filter::HighShelf => a * a / shelf,
        Filter::Peak => (base + r * a * a) / (base + r / (a * a)),
    }
    .log10()
}
fn graph(ui: &mut Ui, c: &mut Curve, index: &mut usize) {
    let (frame, _) = ui.allocate_exact_size(vec2(ui.available_width(), 216.), Sense::hover());
    let r = frame.shrink2(vec2(21., 20.));
    if !ui.is_rect_visible(frame) || r.width() < 24. {
        return;
    }
    let x_at = |n: u16| r.left() + (f32::from(n) / 20.).log10() / 3. * r.width();
    let hz_at = |x: f32| 20. * 10f32.powf(((x - r.left()) / r.width()).clamp(0., 1.) * 3.);
    let y_at = |gain: f32| r.center().y - gain.clamp(-12., 12.) * r.height() / 24.;
    let point = |b: Band| pos2(x_at(b.frequency), y_at(f32::from(b.gain) / 10.));
    let painter = ui.painter_at(frame);
    for n in [-12, -6, 0, 6, 12] {
        let y = y_at(n as f32);
        painter.hline(
            r.x_range(),
            y,
            Stroke::new(1., if n == 0 { EDGE } else { BG }),
        );
        painter.text(
            pos2(r.left() - 4., y),
            Align2::RIGHT_CENTER,
            n.to_string(),
            FontId::proportional(10.),
            INK,
        );
    }
    let mut next = r.left() - 1.;
    for (n, s) in [
        (20, "20"),
        (50, "50"),
        (100, "100"),
        (200, "200"),
        (500, "500"),
        (1000, "1k"),
        (2000, "2k"),
        (5000, "5k"),
        (10000, "10k"),
        (20000, "20k"),
    ] {
        let x = x_at(n);
        painter.vline(x, r.y_range(), Stroke::new(1., BG));
        if x >= next {
            painter.text(
                pos2(x, r.bottom() + 6.),
                Align2::CENTER_TOP,
                s,
                FontId::proportional(10.),
                INK,
            );
            next = x + 25.;
        }
    }
    let key = ui.id().with("mic-eq-point");
    let response = ui.interact(frame, key, Sense::click_and_drag());
    let nearest = |at: Pos2| {
        c.bands
            .iter()
            .enumerate()
            .map(|(i, b)| (i, point(*b).distance(at)))
            .filter(|(_, d)| *d <= 13.)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|p| p.0)
    };
    let hover = response.hover_pos().and_then(nearest);
    let primary = primary_pointer(&response);
    if response.clicked() && (primary || !response.clicked_by(PointerButton::Primary)) {
        let selected = if primary {
            edit_position(&response).and_then(nearest)
        } else {
            hover
        };
        if let Some(i) = selected {
            *index = i;
        }
    }
    if primary && let Some(at) = edit_press(&response) {
        let chosen = nearest(at);
        ui.data_mut(|d| d.insert_temp(key, chosen));
    }
    if primary
        && (response.dragged() || response.drag_stopped())
        && let Some(i) = ui.data_mut(|d| d.get_temp::<Option<usize>>(key)).flatten()
        && let Some(at) = edit_position(&response)
    {
        *index = i;
        let b = &mut c.bands[i];
        if b.on {
            b.frequency = hz_at(at.x).round() as u16;
            if !matches!(b.filter, Filter::LowPass | Filter::HighPass) {
                b.gain = ((r.center().y - at.y) * 240. / r.height())
                    .round()
                    .clamp(-120., 120.) as i8;
            }
        }
    }
    if response.drag_stopped() {
        ui.data_mut(|d| d.remove::<Option<usize>>(key));
    }
    if hover.is_some() {
        response.on_hover_cursor(CursorIcon::Grab);
    }
    let coords = (0..=170)
        .map(|i| {
            let x = r.left() + r.width() * i as f32 / 170.;
            let hz = hz_at(x) as f64;
            let sum = c
                .bands
                .iter()
                .filter(|b| b.on)
                .map(|&b| contribution(b, hz))
                .sum::<f64>();
            pos2(x, y_at(sum as f32))
        })
        .collect();
    painter.add(egui::Shape::line(coords, Stroke::new(1.6, GREEN)));
    for (i, b) in c.bands.iter().enumerate() {
        let pos = point(*b);
        let color = if b.on { GREEN } else { EDGE };
        if i == *index || hover == Some(i) {
            painter.circle_stroke(pos, 11., Stroke::new(1.2, INK));
        }
        painter.circle_filled(pos, 8., color);
        painter.text(
            pos,
            Align2::CENTER_CENTER,
            (i + 1).to_string(),
            FontId::proportional(11.),
            if b.on { Color32::BLACK } else { INK },
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_primary_drag_edits_a_mic_level() {
        crate::ui::test_input::assert_primary_field(2.5, "2.5", |ui, gain| {
            decimal(ui, "Gain", gain, -12., 12., " dB")
        });
    }

    #[test]
    fn only_primary_drag_moves_a_mic_band() {
        crate::ui::test_input::assert_primary_drag(
            Curve::new(Preset::Podcast),
            8.,
            vec2(25., 20.),
            |ui, c| graph(ui, c, &mut 0),
        );
    }

    #[test]
    fn clicking_an_eq_point_selects_the_band_at_release() {
        use crate::ui::test_input::{drag, frame, handle};
        let ctx = Context::default();
        let mut curve = Curve::new(Preset::Podcast);
        let mut index = curve.bands.len() - 1;
        let mut draw = |events| frame(&ctx, 540., events, |ui| graph(ui, &mut curve, &mut index));
        let at = handle(&draw(vec![]), 8.);
        let [hover, press, moved, release] = drag(at, at, PointerButton::Primary);
        draw(vec![hover, press]);
        draw(vec![moved, release, Event::PointerMoved(Pos2::ZERO)]);
        assert_eq!(index, curve.bands.iter().position(|b| b.on).unwrap());
        assert_eq!(curve, Curve::new(Preset::Podcast));
    }

    #[test]
    fn a_focused_eq_graph_keeps_non_pointer_activation() {
        use crate::ui::test_input::{activate, frame, handle, key};
        for keyboard in [true, false] {
            let ctx = Context::default();
            let mut curve = Curve::new(Preset::Podcast);
            let mut index = curve.bands.len() - 1;
            let mut draw = |events| {
                let mut id = Id::NULL;
                let result = frame(&ctx, 540., events, |ui| {
                    id = ui.id().with("mic-eq-point");
                    graph(ui, &mut curve, &mut index);
                });
                (result, id)
            };
            let (result, id) = draw(vec![]);
            let at = handle(&result, 8.);
            draw(vec![Event::PointerMoved(at)]);
            ctx.memory_mut(|m| m.request_focus(id));
            draw(vec![]);
            let event = if keyboard {
                key(Key::Space)
            } else {
                activate(id, accesskit::Action::Click)
            };
            draw(vec![event]);
            assert_eq!(
                index,
                curve.bands.iter().position(|b| b.on).unwrap(),
                "keyboard={keyboard}"
            );
            assert_eq!(curve, Curve::new(Preset::Podcast));
        }
    }

    #[test]
    fn band_editor_preserves_all_band_values_when_rendered() {
        for width in [280., 540., 1050.] {
            let ctx = Context::default();
            let original = Curve::new(Preset::Podcast);
            let mut curve = original;
            for index in 0..curve.bands.len() {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 500.))),
                        ..Default::default()
                    },
                    |ui| {
                        band_editor(ui, Id::new("test-eq"), index, &mut curve.bands[index]);
                    },
                );
            }
            assert_eq!(curve, original);
        }
    }

    #[test]
    fn band_response_is_in_db_and_centered_on_the_control() {
        let mut b = Curve::new(Preset::Podcast).bands[1];
        for gain in [-120, -37, 0, 84, 120] {
            b.gain = gain;
            assert!(
                (contribution(b, f64::from(b.frequency)) - f64::from(gain) * 0.1).abs() < 0.001
            );
        }
        for f in Filter::ALL {
            b.filter = f;
            for hz in [20., 200., 1000., 20000.] {
                assert!(contribution(b, hz).is_finite());
            }
        }
    }
}

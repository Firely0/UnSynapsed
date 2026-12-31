//! A preset is one gesture. Keep profile fields independent so a different
//! camera backend can still restore the settings whose ranges it recognizes.
use super::*;
use crate::catalog::camera::{Dial, Feature, Framing, Picture, Property, STYLES, Unit, Views};
use std::collections::BTreeMap;

pub(super) fn merge(pid: u16, fields: &mut BTreeMap<String, Value>, live: Option<Value>) {
    let Some(Value::Picture(mut pic)) = live else {
        return;
    };
    let mut saved = false;
    for (p, base) in pic.parts() {
        let Some(&v) = fields.get(p.label()) else {
            continue;
        };
        if !p.accepts(pid, p.value(base), v) {
            continue;
        }
        match (p, v) {
            (Property::Brightness, Value::Camera(n)) => pic.levels[0] = n,
            (Property::Contrast, Value::Camera(n)) => pic.levels[1] = n,
            (Property::Saturation, Value::Camera(n)) => pic.levels[2] = n,
            (Property::Sharpness, Value::Optics(d)) => pic.sharpness = Some(d.value as u8),
            (Property::Gain, Value::Optics(d)) => pic.gain = Some(d.value as u8),
            (Property::Balance, Value::Optics(d)) => pic.balance = d,
            _ => continue,
        }
        saved = true;
    }
    if saved {
        fields.insert(Property::Picture.label().into(), Value::Picture(pic));
    }
}

pub(super) fn covers(pid: u16, c: Control) -> bool {
    let Control::Camera(p) = c else {
        return false;
    };
    Picture::draft(pid).is_some_and(|pic| pic.parts().any(|(q, _)| q == p))
        || Framing::draft(pid).is_some_and(|v| v.parts().any(|(q, _)| q == p))
}

pub(super) fn label(p: Property, d: Dial) -> String {
    match p {
        Property::Flicker => match d.value {
            1 => "50 Hz",
            2 => "60 Hz",
            _ => tr("Off"),
        }
        .to_owned(),
        Property::Isp(f) => notice(f.display(d)),
        Property::LowLight => if d.value == 0 { tr("Off") } else { tr("On") }.to_owned(),
        Property::Balance if d.auto != Some(true) => format!("{} K", d.value),
        _ => notice(d.label()),
    }
}

pub(super) fn picture_label(pid: u16, p: Picture) -> String {
    format!(
        "{} · {} / {} / {} · {}",
        tr(STYLES[p.index(pid)]),
        p.levels[0],
        p.levels[1],
        p.levels[2],
        label(Property::Balance, p.balance)
    )
}

fn quality(ui: &mut Ui, d: &mut Dial) {
    let mut auto = d.value < 10;
    let key = ui.id().with("mjpeg");
    let (mut last_mode, mut fixed) = ui
        .data(|s| s.get_temp::<(i32, i32)>(key))
        .unwrap_or((5, 80));
    match d.value {
        5 | 7 => last_mode = d.value,
        10..=90 => fixed = d.value,
        _ => {}
    }
    let old = auto;
    field_switch(ui, &mut auto, tr("Auto"));
    if old != auto {
        d.value = if auto { last_mode } else { fixed };
    }
    if auto {
        let template = *d;
        preset_choices(ui, &mut d.value, &[5, 7], |v| {
            notice(Feature::Compression.display(Dial {
                value: v,
                ..template
            }))
            .to_string()
        });
        if d.value == -1 {
            caption(
                ui,
                tr("The camera reports Auto without specifying Performance or Quality."),
            );
        }
    } else {
        amount(ui, "Quality", &mut d.value, 10..=90, 1, "", true);
    }
    ui.data_mut(|s| s.insert_temp(key, (last_mode, fixed)));
}
pub(super) fn dial(ui: &mut Ui, p: Property, d: &mut Dial, header: Option<CardHeaderSwitch>) {
    if p == Property::Isp(Feature::Compression) {
        quality(ui, d);
        return;
    }
    if p == Property::Flicker {
        let template = *d;
        let choices: Vec<_> = (d.min..=d.max).collect();
        preset_choices(ui, &mut d.value, &choices, |v| {
            label(
                p,
                Dial {
                    value: v,
                    ..template
                },
            )
        });
        return;
    }
    if let Property::Isp(f @ crate::catalog::camera::Feature::Compensation) = p {
        if scaled_amount(
            ui,
            "exposure-compensation",
            &mut d.value,
            d.min..=d.max,
            1,
            (" EV", 1),
            true,
        ) {
            f.normalize(d);
        }
        return;
    }
    if let Property::Isp(f) = p
        && !f.toggle()
    {
        if f == Feature::ViewAngle && f.coarse(*d) {
            caption(
                ui,
                tr("The camera reports a cropped view. Check the preview for Medium or Narrow."),
            );
        }
        let values = f.options(*d);
        let template = *d;
        preset_choices(ui, &mut d.value, &values, |v| {
            notice(f.display(Dial {
                value: v,
                ..template
            }))
            .to_string()
        });
        return;
    }
    if matches!(p, Property::LowLight | Property::Isp(_)) {
        let mut on = d.value == 1;
        master_switch(ui, header, &mut on, tr(p.label()));
        if p == Property::Isp(Feature::ExposureLimit) {
            caption(
                ui,
                tr(
                    "Shutter Guard limits automatic exposure in bright light. The physical privacy cover works independently.",
                ),
            );
        }
        d.value = i32::from(on);
        return;
    }
    if let Some(auto) = d.auto.as_mut() {
        if let Some(header) = header {
            let alternate = if p == Property::Focus {
                tr("Auto Focus")
            } else {
                tr("Auto Exposure")
            };
            header.dynamic(ui, auto, tr(p.group()), alternate);
        } else {
            field_switch(ui, auto, &trf!("Auto {0}", tr(p.label())));
        }
        if *auto && matches!(p, Property::Exposure | Property::Focus) {
            return;
        }
    }
    let suffix = match (p, d.unit) {
        (Property::Balance, _) => " K",
        (_, Unit::Degrees) => "°",
        (_, Unit::ArcSeconds) => "″",
        (_, Unit::Ticks) => " × 0.1 ms",
        (_, Unit::Stops) => " log₂ s",
        _ => "",
    };
    if d.auto != Some(true) && !matches!(d.unit, Unit::Native | Unit::Degrees) {
        caption(ui, label(p, *d));
    }
    amount(
        ui,
        p.label(),
        &mut d.value,
        d.min..=d.max,
        d.step,
        suffix,
        d.auto != Some(true),
    );
}

pub(super) fn framing(ui: &mut Ui, v: &mut Framing, views: Views) {
    let before = *v;
    let selected = views.selected(*v);
    let destination = views.destination(*v);
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Preset"));
        for i in 1..=5 {
            let candidate = views.recall(*v, i);
            let button = Button::selectable(i == selected, i.to_string()).min_size(vec2(38., 28.));
            let pick = ui.add_enabled(candidate.is_some(), button);
            if let Some(view) = candidate {
                if pick.on_hover_text(notice(view.label())).clicked() {
                    *v = view;
                }
            } else {
                pick.on_disabled_hover_text(tr(
                    "This saved view is outside the current camera range.",
                ));
            }
        }
    });
    let z = &mut v.axes[0];
    if z.min == 100 {
        ui.label(tr("Zoom"));
        scaled_amount(
            ui,
            "camera-zoom",
            &mut z.value,
            z.min..=z.max,
            z.step,
            ("×", 2),
            true,
        );
    } else {
        dial(ui, Property::Zoom, z, None);
    }
    let enabled = v.axes[0].value > v.axes[0].min;
    if !enabled && before.axes[0].value != v.axes[0].value {
        v.center();
    }
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal_wrapped(|ui| {
            let size = vec2(220., 132.);
            let (r, drag) = ui.allocate_exact_size(size, Sense::click_and_drag());
            let ratio =
                (v.axes[0].min.max(1) as f32 / v.axes[0].value.max(1) as f32).clamp(0.1, 1.);
            let travel = size * (1. - ratio);
            let track = r.shrink2(size * ratio * 0.5);
            if enabled
                && (drag.clicked() || drag.dragged())
                && let Some(pos) = drag.interact_pointer_pos()
            {
                let shift = pos - r.center();
                let [_, x, y] = &mut v.axes;
                for (d, delta, span) in [(x, shift.x, travel.x), (y, -shift.y, travel.y)] {
                    let f = (0.5 + delta / span.max(1.)).clamp(0., 1.);
                    let n = ((d.max - d.min) as f32 * f / d.step as f32).round() as i32;
                    d.value = d.min + n.min((d.max - d.min) / d.step) * d.step;
                }
            }
            let [_, x, y] = v.axes;
            let unit = |d: Dial| (d.value - d.min) as f32 / (d.max - d.min) as f32;
            let center = track.min + vec2(unit(x) * travel.x, (1. - unit(y)) * travel.y);
            let paint = ui.painter();
            paint.rect_filled(r, 3., Color32::from_gray(7));
            for n in 1..=2 {
                let y = r.top() + r.height() * n as f32 / 3.;
                let x = r.left() + r.width() * n as f32 / 3.;
                let grid = Stroke::new(1., Color32::from_gray(49));
                paint.hline(r.x_range(), y, grid);
                paint.vline(x, r.y_range(), grid);
            }
            paint.rect_stroke(
                Rect::from_center_size(center, size * ratio),
                2.,
                Stroke::new(1.5, GREEN),
                StrokeKind::Inside,
            );
            paint.circle_filled(center, 2.7, GREEN);
            ui.vertical(|ui| {
                caption(ui, trf!("Pan  {0}", notice(x.label())));
                caption(ui, trf!("Tilt  {0}", notice(y.label())));
                if command(ui, tr("Center")).clicked() {
                    v.center();
                }
            });
        });
        dial(ui, Property::Pan, &mut v.axes[1], None);
        dial(ui, Property::Tilt, &mut v.axes[2], None);
    });
    if *v != before && v.preset == 0 {
        v.preset = destination;
    }
}

pub(super) fn editor(ui: &mut Ui, pid: u16, pic: &mut Picture) {
    let cur = pic.index(pid);
    let key = ui.id().with("last-custom");
    let custom = ui.data_mut(|db| {
        if cur == 4 {
            db.insert_temp(key, *pic);
        }
        db.get_temp::<Picture>(key)
            .filter(|v| v.same_range(*pic) && v.valid(pid))
    });
    ComboBox::from_id_salt("image-preset")
        .selected_text(tr(STYLES[cur]))
        .width(ui.available_width().min(230.))
        .show_ui(ui, |ui| {
            for (n, text) in STYLES.iter().enumerate() {
                let choice = if n == 4 { custom } else { pic.preset(pid, n) };
                ui.add_enabled_ui(choice.is_some(), |ui| {
                    if ui
                        .selectable_label(n == cur, tr(text))
                        .on_disabled_hover_text(if n == 4 {
                            tr("Adjust a slider to make a custom preset.")
                        } else {
                            tr("This white balance is outside the available range.")
                        })
                        .clicked()
                        && let Some(v) = choice
                    {
                        *pic = v;
                    }
                });
            }
        });
    for (label, n) in [tr("Brightness"), tr("Contrast"), tr("Saturation")]
        .into_iter()
        .zip(pic.levels.iter_mut())
        .chain(
            [
                (tr("Sharpness"), pic.sharpness.as_mut()),
                (tr("Gain"), pic.gain.as_mut()),
            ]
            .into_iter()
            .filter_map(|(l, v)| v.map(|v| (l, v))),
        )
    {
        ui.label(label);
        amount(ui, label, n, 0..=255, 1, "", true);
    }
    dial(ui, Property::Balance, &mut pic.balance, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compensation_slider_keeps_the_camera_specific_ranges() {
        let property = Property::Isp(Feature::Compensation);
        for pid in [0xe08, 0xe0a, 0xe0b] {
            let Some(Value::Optics(mut control)) = property.draft(pid) else {
                panic!("missing compensation for {pid:04x}");
            };
            let before = control;
            let ctx = Context::default();
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(420.);
                dial(ui, property, &mut control, None);
            });
            assert_eq!(before, control);
        }
    }

    #[test]
    fn camera_settings_share_the_individual_controls_and_honor_live_limits() {
        let pid = 0xe0c;
        let draft = Picture::draft(pid).unwrap();
        let mut values = BTreeMap::from([("Brightness".into(), Value::Camera(96))]);
        merge(pid, &mut values, Some(Value::Picture(draft)));
        let Value::Picture(pic) = values["Image Preset"] else {
            panic!()
        };
        assert_eq!(pic.levels, [96, 128, 128]);
        let mut profiles = crate::product::Profiles::default();
        let warm = draft.preset(pid, 3).unwrap();
        save_setting(
            &mut profiles,
            "A".into(),
            pid,
            "Image Preset".into(),
            Value::Picture(warm),
            Default::default(),
        );
        let mut saved = profiles.settings["A"][&pid].clone();
        assert!(!saved.contains_key("Image Preset"));
        assert_eq!(saved["Brightness"], Value::Camera(128));
        assert_eq!(saved["White Balance"], Value::Optics(warm.balance));
        let mut live = draft;
        live.balance.min += 100;
        merge(pid, &mut saved, Some(Value::Picture(live)));
        assert_eq!(saved["Image Preset"], Value::Picture(live));
        merge(pid, &mut saved, Some(Value::Picture(draft)));
        assert_eq!(saved["Image Preset"], Value::Picture(warm));
    }
}

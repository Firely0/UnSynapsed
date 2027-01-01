//! A preset is one gesture. Keep profile fields independent so a different
//! camera backend can still restore the settings whose ranges it recognizes.
use super::*;
use crate::catalog::camera::{Dial, Feature, Framing, Picture, Property, STYLES, Unit, Views};
use std::collections::BTreeMap;

// Use example ranges only when the editor has no readings. A missing or
// failed property in a live set must stay unknown.
pub(super) fn merge_profile(
    pid: u16,
    fields: &mut BTreeMap<String, Value>,
    views: Views,
    readings: &[(Control, Result<Value, String>, Option<Value>)],
) {
    let (picture, framing) = if readings.is_empty() {
        (Picture::draft(pid), Framing::draft(pid))
    } else {
        let mut values = readings.iter().filter_map(|(_, v, _)| v.as_ref().ok());
        let picture = values.clone().find_map(|v| match v {
            Value::Picture(pic) => Some(*pic),
            _ => None,
        });
        let framing = values.find_map(|v| match v {
            Value::Framing(f) => Some(*f),
            _ => None,
        });
        (picture, framing)
    };
    if let Some(pic) = picture {
        merge_picture(pid, fields, pic);
    }
    if let Some(view) = framing.and_then(|base| views.active(base)) {
        fields.insert(Property::View.label().into(), Value::Framing(view));
    }
}

fn merge_picture(pid: u16, fields: &mut BTreeMap<String, Value>, mut pic: Picture) {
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
                && primary_pointer(&drag)
                && (drag.clicked() || drag.dragged() || drag.drag_stopped())
                && let Some(pos) = edit_position(&drag)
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
    if cur == 4 && RowGesture::held_start(ui).is_none() {
        ui.data_mut(|db| db.insert_temp(key, *pic));
    }
    let custom = ui
        .data(|db| db.get_temp::<Picture>(key))
        .filter(|v| v.same_range(*pic) && v.valid(pid));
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
    fn changing_contrast_after_cancel_keeps_the_original_brightness() {
        use crate::catalog::units::Unit;
        use crate::ui::test_input::{drag, frame, key};
        #[derive(Clone, Copy, Debug)]
        enum Interrupt {
            Escape,
            Disable,
            Hide,
            Replace,
            Refresh,
            RefreshOnPress,
            RefreshToLoaded,
            SameReading,
            Profile,
        }
        use Interrupt::*;
        let pid = 0xe0c;
        let c = Control::Camera(Property::Picture);
        let drafts = PRODUCTS[&pid].controls.contains(&c);
        assert_eq!(drafts, cfg!(any(windows, target_os = "linux")));
        for (live, interrupt) in [
            (true, Escape),
            (true, Disable),
            (true, Hide),
            (true, Replace),
            (true, Refresh),
            (true, RefreshOnPress),
            (true, SameReading),
            (true, RefreshToLoaded),
            (true, Profile),
            (false, Escape),
            (false, Disable),
            (false, Hide),
            (false, Profile),
        ] {
            let dir = tempfile::tempdir().unwrap();
            unsynapsed_engine::simulation::with_library_root(dir.path(), || {
                let ctx = Context::default();
                let (mut app, script) = App::scripted(&ctx);
                let mut old = Picture::draft(pid).unwrap();
                app.hardware.select(pid);
                if live {
                    app.hardware.connected.push(pid);
                    app.hardware
                        .arrivals
                        .insert(pid, Unit::new(pid, b"camera", 1));
                    app.hardware
                        .received(pid, Ok(vec![(c, Ok(Value::Picture(old)))]));
                }
                let mut before = app.library.clone();
                let draw = |app: &mut App, events| {
                    frame(&ctx, 460., events, |ui| {
                        app.product_controls(ui, pid, Some((c.tab_for(pid), control_group(c))));
                    })
                };
                let knob = |out: &FullOutput, n: usize| {
                    out.shapes
                        .iter()
                        .filter_map(|s| match &s.shape {
                            Shape::Circle(c) if c.radius == 8. && c.fill == GREEN => Some(c.center),
                            _ => None,
                        })
                        .nth(n)
                };
                let first = draw(&mut app, vec![]);
                // Offline drafts come from the platform catalog. Exercise the
                // simulated live readings even where the camera backend is absent.
                if !live && !drafts {
                    assert!(knob(&first, 0).is_none());
                    assert!(script.next_request().is_none());
                    return;
                }
                let rail = |out: &FullOutput, n| knob(out, n).expect("picture slider");
                // A separate preview was already loaded before the gesture.
                let mut prior = old;
                prior.levels[2] = 91;
                if live {
                    app.hardware.readings[0].2 = Some(Value::Picture(prior));
                } else {
                    app.hardware
                        .drafts
                        .insert(setting_key(c), Value::Picture(prior));
                }
                let start = rail(&draw(&mut app, vec![]), 0);
                let [hover, press, moved, release] =
                    drag(start, start + vec2(50., 0.), PointerButton::Primary);
                draw(&mut app, vec![hover, press]);
                if !matches!(interrupt, RefreshOnPress) {
                    let held = draw(&mut app, vec![moved]);
                    assert!(rail(&held, 0).x > start.x + 20.);
                }
                assert_eq!(app.library, before);
                assert!(script.next_request().is_none());
                match interrupt {
                    Escape => {
                        draw(&mut app, vec![key(Key::Escape)]);
                    }
                    Disable => {
                        frame(&ctx, 460., vec![], |ui| {
                            ui.disable();
                            app.product_controls(ui, pid, Some((c.tab_for(pid), control_group(c))));
                        });
                    }
                    Hide => {
                        frame(&ctx, 460., vec![], |_| {});
                    }
                    Profile => {
                        before
                            .products
                            .entry(PRODUCTS[&pid].model)
                            .or_default()
                            .copy_active("Other".into(), false);
                        app.commit_library(before.clone()).unwrap();
                        prior = old;
                    }
                    SameReading => {
                        app.hardware
                            .received(pid, Ok(vec![(c, Ok(Value::Picture(old)))]));
                        draw(&mut app, vec![release]);
                        let Some((_, Job::Change(change), _)) = script.next_request() else {
                            panic!("identical refresh dropped the drag");
                        };
                        assert_eq!(change.previous, Value::Picture(old));
                        let Value::Picture(new) = change.next else {
                            panic!()
                        };
                        assert_ne!(new.levels[0], old.levels[0]);
                        assert_eq!(new.levels[2], prior.levels[2]);
                        assert!(script.next_request().is_none());
                        return;
                    }
                    Replace | Refresh | RefreshOnPress | RefreshToLoaded => {
                        if matches!(interrupt, Replace) {
                            app.hardware
                                .arrivals
                                .insert(pid, Unit::new(pid, b"camera", 2));
                        }
                        if matches!(interrupt, Replace | RefreshToLoaded) {
                            old = prior;
                        } else {
                            old.levels[0] = 77;
                        }
                        app.hardware.readings.clear();
                        app.hardware
                            .received(pid, Ok(vec![(c, Ok(Value::Picture(old)))]));
                        prior = old;
                    }
                }
                draw(&mut app, vec![release]);
                assert_eq!(app.library, before, "{interrupt:?}");
                assert!(script.next_request().is_none());

                let contrast = rail(&draw(&mut app, vec![]), 1);
                for event in drag(contrast, contrast + vec2(45., 0.), PointerButton::Primary) {
                    draw(&mut app, vec![event]);
                }
                let profiles = &app.library.products[&PRODUCTS[&pid].model];
                let saved = &profiles.settings[&profiles.selected][&pid];
                assert_ne!(saved["Contrast"], Value::Camera(old.levels[1]));
                assert_eq!(saved["Brightness"], Value::Camera(old.levels[0]));
                assert_eq!(saved["Saturation"], Value::Camera(prior.levels[2]));
                if live {
                    let Some((_, Job::Change(change), _)) = script.next_request() else {
                        panic!("expected a camera change");
                    };
                    assert_eq!(change.previous, Value::Picture(old));
                    let Value::Picture(new) = change.next else {
                        panic!()
                    };
                    assert_eq!(new.levels[0], old.levels[0]);
                    assert_eq!(new.levels[2], prior.levels[2]);
                    assert_eq!(saved["Contrast"], Value::Camera(new.levels[1]));
                }
                assert!(script.next_request().is_none());
            });
        }
    }

    #[test]
    fn only_primary_drag_moves_the_camera_view() {
        let mut view = Framing::draft(0xe08).unwrap();
        view.axes[0].value = 200;
        crate::ui::test_input::assert_primary_drag(view, 2.7, vec2(25., 20.), |ui, v| {
            framing(ui, v, Views::default())
        });
    }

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
        let failed = [(
            Control::Camera(Property::Picture),
            Err("Unavailable".into()),
            None,
        )];
        merge_profile(pid, &mut values, Views::default(), &failed);
        assert!(!values.contains_key("Image Preset"));
        merge_profile(pid, &mut values, Views::default(), &[]);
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
        merge_picture(pid, &mut saved, live);
        assert_eq!(saved["Image Preset"], Value::Picture(live));
        merge_picture(pid, &mut saved, draft);
        assert_eq!(saved["Image Preset"], Value::Picture(warm));
    }
}

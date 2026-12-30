//! Per-effect properties and playback rows, dispatched from the shared
//! right-column controls so each Kind keeps its timing semantics.
use super::panel;
use super::*;
mod trigger;
pub(super) use trigger::controls as triggers;

pub(super) fn properties(ui: &mut Ui, l: &mut Layer, center: &mut bool) {
    let k = l.kind;
    let spec = panel::spec(k);
    if k == Kind::Reactive {
        ui.label(tr("Fade duration"));
        ui.horizontal_wrapped(|ui| {
            for (ms, name) in crate::studio::REACTIVE_DURATIONS.into_iter().zip([
                tr("Fast"),
                tr("Medium"),
                tr("Slow"),
            ]) {
                ui.selectable_value(&mut l.motion.period, Some(ms), name)
                    .on_hover_text(format!("{ms} ms"));
            }
        });
        ui.checkbox(&mut l.motion.random_color, tr("Random color"));
        if !l.button_trigger() {
            ui.weak(tr("Hover over a key to preview. For device playback, use one visible layer with a fixed color across a whole zone."));
            ui.weak(tr("Layered effects sample selected keys while playing."));
        }
        return;
    }
    if let Some(range) = k.speed() {
        let mut speed = l.motion.speed.unwrap_or_else(|| k.base_speed());
        if labeled_slider(ui, Slider::new(&mut speed, range), tr("Speed")).changed() {
            l.motion.speed = Some(speed);
            l.motion.period = None;
        }
        if spec.width {
            let min = if k == Kind::Ripple { 100 } else { 10 };
            labeled_slider(
                ui,
                Slider::new(&mut l.motion.width, min..=400).clamping(SliderClamping::Edits),
                tr("Width"),
            );
        }
        if spec.split {
            ui.checkbox(&mut l.motion.split, tr("Split"));
        }
        if k == Kind::Wave {
            let mut pause = l.motion.pause as f32 / 1000.;
            ui.horizontal(|ui| {
                ui.label(tr("Pause"));
                if ui
                    .add(
                        DragValue::new(&mut pause)
                            .range(0.0..=60.)
                            .speed(0.05)
                            .suffix(" s"),
                    )
                    .changed()
                {
                    l.motion.pause = (pause * 1000.).round() as u32;
                }
            });
        }
    }
    if k.has_center() && l.pixels.is_some() {
        ui.horizontal_wrapped(|ui| {
            ui.toggle_value(center, tr("Set center"))
                .on_hover_text(tr("Select a point on the device canvas"));
            if small(ui, tr("Recenter")).clicked() {
                l.motion.center = [500; 2];
                l.motion.canvas_center = None;
                *center = false;
            }
        });
        ui.horizontal_wrapped(|ui| {
            let mut shared = l.motion.canvas_center.is_some();
            if ui.checkbox(&mut shared, tr("Canvas center")).changed() {
                l.motion.canvas_center = shared.then_some([0; 2]);
            }
            if let Some(at) = &mut l.motion.canvas_center {
                for (key, value) in ["X", "Y"].into_iter().zip(at) {
                    ui.label(key);
                    ui.add(DragValue::new(value).range(-1000..=1000));
                }
            }
        });
    }
    if k == Kind::Audio {
        let mut gain = l.motion.audio_gain();
        if labeled_slider(
            ui,
            Slider::new(&mut gain, 1..=crate::studio::MAX_AUDIO_GAIN).suffix("%"),
            tr("Gain"),
        )
        .changed()
        {
            l.motion.set_audio_gain(gain);
        }
    }
    if k == Kind::Starlight {
        labeled_slider(
            ui,
            Slider::new(&mut l.motion.density, 1..=10),
            tr("Density"),
        );
    }
    if k.has_gradient() || k == Kind::Audio {
        ui.checkbox(&mut l.motion.palette, tr("Custom gradient"));
    }
}

const LOCK_HINT: &str = "Follows the lock indicator when available. Otherwise the layer starts off and toggles on detected presses.";

pub(super) fn playback(ui: &mut Ui, l: &mut Layer) {
    let k = l.kind;
    let spec = panel::spec(k);
    if l.motion.trigger.is_none() && (l.motion.toggle_on_keys || l.can_toggle_keys()) {
        let lock = l.lock_key().is_some();
        let hint = if lock {
            tr(LOCK_HINT)
        } else {
            tr("Starts off. Press any selected key to toggle the whole layer during playback.")
        };
        ui.checkbox(
            &mut l.motion.toggle_on_keys,
            tr("Toggle layer on selected keys"),
        )
        .on_hover_text(hint);
        if lock && l.motion.toggle_on_keys {
            ui.weak(hint);
        }
    }
    if spec.timed {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Duration"));
            let mut p = l.period().max(1);
            if ui
                .add(
                    DragValue::new(&mut p)
                        .range(1..=crate::studio::MAX_LENGTH)
                        .speed(10)
                        .suffix(" ms"),
                )
                .changed()
            {
                l.motion.period = Some(p);
                l.motion.speed = None;
            }
            if small(ui, tr("Fit clip")).clicked() {
                l.motion.period = None;
                l.motion.speed = None;
            }
        });

        if matches!(
            l.motion.trigger,
            Some(crate::studio::Trigger::Input {
                stop: crate::studio::trigger::Stop::Toggle,
                ..
            })
        ) {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Playback"));
            let mut repeat = l.motion.cycles == 0;
            if ui.checkbox(&mut repeat, tr("Loop")).changed() {
                l.motion.cycles = if repeat { 0 } else { 1 };
            }
            if !repeat {
                ui.add(
                    DragValue::new(&mut l.motion.cycles)
                        .range(1..=100)
                        .suffix("×"),
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn singleton_lock_disclosure_fits_and_changes_back_when_adding_another_key() {
        let old = Language::current();
        let map = crate::studio::layout::find(0x26c, 1).unwrap();
        let key = |usage| map.visible().find(|c| c.key == Some(usage)).unwrap().id;
        for &language in Language::ALL {
            language.activate();
            if language == Language::German {
                assert!(tr(LOCK_HINT).starts_with("Folgt der Statusanzeige"));
            }
            let ctx = Context::default();
            crate::ui::style::configure(&ctx);
            for scale in [1., 2.] {
                ctx.set_pixels_per_point(scale);
                let mut l = Layer::new(Kind::Wave, 4000);
                l.motion.toggle_on_keys = true;
                l.target = Some(Output::Product(0x26c));
                l.pixels = Some(crate::studio::layout::Selection {
                    layout: 1,
                    cells: [key(0x39)].into(),
                });
                let draw = |l: &mut Layer| {
                    crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(258., 600.))),
                            ..Default::default()
                        },
                        |ui| playback(ui, l),
                    )
                };
                draw(&mut l);
                for lock in [true, false] {
                    if !lock {
                        l.pixels.as_mut().unwrap().cells.insert(key(4));
                    }
                    let before = l.clone();
                    let frame = draw(&mut l);
                    assert_eq!(before, l);
                    assert_eq!(
                        frame
                            .shapes
                            .iter()
                            .any(|s| matches!(&s.shape, Shape::Text(t)
                                if t.galley.text() == tr(LOCK_HINT)
                                && !t.galley.elided
                                && s.clip_rect.expand(1.).contains_rect(t.visual_bounding_rect())
                            )),
                        lock,
                        "{language:?} at {scale}"
                    );
                }
            }
        }
        old.activate();
    }
}

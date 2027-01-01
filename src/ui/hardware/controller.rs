use super::*;
use crate::catalog::gamepad::{self, Socd, Trigger, UsbMode};

#[derive(Clone, Copy, Default)]
pub(super) enum TriggerSource {
    #[default]
    Draft,
    Preview(Trigger),
    Live(Trigger),
}

fn previous_bank(ui: &mut Ui, current: Trigger, readings: [Option<Trigger>; 2]) -> Option<Trigger> {
    #[derive(Clone, Copy)]
    struct Previous {
        readings: [Option<Trigger>; 2],
        edit: Trigger,
    }

    let local = ui.id().with("previous-trigger");
    ui.data_mut(|data| {
        let last = data.get_temp::<Previous>(local);
        data.insert_temp(
            local,
            Previous {
                readings,
                edit: current,
            },
        );
        last.filter(|prior| prior.readings == readings)
            .map(|prior| prior.edit)
    })
}

pub(super) fn trigger(
    ui: &mut Ui,
    t: &mut Trigger,
    alternate: Option<Trigger>,
    source: TriggerSource,
) {
    if let Some(next) = option_strip(ui, &[tr("Analog"), tr("Digital")], usize::from(t.digital())) {
        let digital = next != 0;
        // Preview switches leave both readings unchanged. Keep the last edit
        // for each mode there, but never send a cached preview to the device.
        let (active, local) = match source {
            TriggerSource::Draft => (None, true),
            TriggerSource::Preview(active) => (Some(active), true),
            TriggerSource::Live(active) => (Some(active), false),
        };
        let previous = if local {
            previous_bank(ui, *t, [active, alternate])
        } else {
            None
        };
        *t = [previous, alternate, active]
            .into_iter()
            .flatten()
            .find(|v| v.digital() == digital && v.valid())
            .unwrap_or(if digital {
                Trigger::Digital {
                    point: 10,
                    rapid: false,
                }
            } else {
                Trigger::Analog { start: 0, end: 100 }
            });
    }
    match t {
        Trigger::Analog { start, end } => trigger_range(ui, start, end),
        Trigger::Digital { point, rapid } => {
            ui.label(tr("Actuation point (%)"));
            card_slider(ui, "actuation", point, 1..=100, true);
            field_switch(ui, rapid, tr("Rapid Trigger"));
        }
    }
}

// Keep both handles on a fixed 0–100% scale. Remember the handle for
// the entire drag, even when the two values are just one point apart.
fn trigger_range(ui: &mut Ui, start: &mut u8, end: &mut u8) {
    ui.horizontal_wrapped(|ui| {
        let mut edge = |label: &str, value: &mut u8, min, max| {
            ui.label(label);
            ui.add(numeric_drag(value, min..=max, |field| {
                field.update_while_editing(false).suffix("%")
            }));
        };
        edge(tr("Start"), start, 0, end.saturating_sub(1));
        edge(tr("End"), end, start.saturating_add(1).min(100), 100);
    });
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click_and_drag());
    let y = rect.center().y;
    let x = rect.left() + 8.;
    let span = (rect.width() - 16.).max(1.);
    let pos = |n: u8| x + span * f32::from(n) / 100.;
    if primary_pointer(&response)
        && let Some(at) = edit_position(&response)
    {
        let id = response.id.with("start-handle");
        if let Some(from) = edit_press(&response) {
            let left = from.x <= (pos(*start) + pos(*end)) / 2.;
            ui.data_mut(|cache| cache.insert_temp(id, left));
        }
        let left = ui.data(|cache| cache.get_temp::<bool>(id));
        let pct = (((at.x - x) / span).clamp(0., 1.) * 100.).round() as u8;
        match left {
            Some(true) => *start = pct.min(end.saturating_sub(1)),
            Some(false) => *end = pct.max(start.saturating_add(1)),
            None => (),
        }
    }
    if !response.is_pointer_button_down_on() {
        ui.data_mut(|cache| cache.remove::<bool>(response.id.with("start-handle")));
    }
    let painter = ui.painter();
    let track = Rect::from_min_size(pos2(rect.left(), y - 3.), vec2(rect.width(), 6.));
    painter.rect_filled(track, 3, SELECTED);
    painter.rect_filled(
        track.with_min_x(pos(*start)).with_max_x(pos(*end)),
        3,
        GREEN,
    );
    for n in [*start, *end] {
        painter.circle_filled(pos2(pos(n), y), 8., GREEN);
    }
}

pub(super) fn usb_mode(ui: &mut Ui, current: &mut UsbMode) {
    for mode in UsbMode::MODES {
        radio_value(
            ui,
            current,
            mode,
            format!("{}   ·   {}", tr(mode.label()), mode.shortcut()),
        );
        ui.indent(mode as u8, |ui| caption(ui, tr(mode.description())));
        ui.add_space(6.);
    }
}

pub(super) fn motors(ui: &mut Ui, pid: u16, steps: &mut [u8; 4], header: Option<CardHeaderSwitch>) {
    let key = ui.make_persistent_id(("motors", pid));
    let mut enabled = steps.iter().any(|&n| n > 0);
    if enabled {
        ui.data_mut(|d| d.insert_temp(key, *steps));
    }
    if master_switch(ui, header, &mut enabled, tr("Enabled")).changed() {
        *steps = if enabled {
            ui.data(|d| d.get_temp(key)).unwrap_or([4; 4])
        } else {
            [0; 4]
        };
    }
    if enabled {
        let mixed = steps.iter().any(|&n| n != steps[0]);
        if mixed {
            caption(
                ui,
                tr("Motors are set individually. Moving the slider sets all four."),
            );
        }
        let mut level = steps[0].max(1);
        if amount(ui, "motor-strength", &mut level, 1..=6, 1, "", true)
            || (mixed && command(ui, trf!("Set all four to {0}", level)).clicked())
        {
            *steps = [level; 4];
        }
        ui.collapsing(tr("Individual motors"), |ui| {
            caption(
                ui,
                tr("Set a motor to 0 to mute it. The main slider adjusts all four together."),
            );
            for (index, label) in [
                tr("Right high"),
                tr("Left high"),
                tr("Right low"),
                tr("Left low"),
            ]
            .into_iter()
            .enumerate()
            {
                ui.label(label);
                amount(ui, label, &mut steps[index], 0..=6, 1, "", true);
            }
        });
    }
}

pub(super) fn deadzone(ui: &mut Ui, n: &mut u8) {
    preset_choices(ui, n, &gamepad::DEADZONES, |pct| format!("{pct}%"));
    if *n < 7 {
        caption(
            ui,
            tr("A low deadzone can register movement while the stick is centered."),
        );
    }
}

pub(super) fn clutch(ui: &mut Ui, n: &mut u8) {
    preset_choices(ui, n, &gamepad::CLUTCH, |pct| format!("{pct}%"));
    caption(
        ui,
        tr("Applies while the controller’s sensitivity clutch is held."),
    );
}

pub(super) fn socd(ui: &mut Ui, pid: u16, mode: &mut Socd) {
    caption(
        ui,
        tr("Choose how the D-pad handles opposite directions pressed together."),
    );
    for &option in gamepad::socd_options(pid) {
        radio_value(ui, mode, option, tr(option.label()));
    }
}

pub(super) fn sleep(ui: &mut Ui, seconds: &mut u16) {
    preset_choices(ui, seconds, &gamepad::TIMEOUTS, |sec| {
        trf!("{0} min", sec / 60)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_input::{drag, frame, label};

    fn click(ctx: &Context, name: &str, mut draw: impl FnMut(&mut Ui)) {
        let pos = label(&frame(ctx, 540., vec![], &mut draw), name);
        for event in drag(pos, pos, PointerButton::Primary) {
            frame(ctx, 540., vec![event], &mut draw);
        }
    }

    const ANALOG: Trigger = Trigger::Analog { start: 8, end: 66 };
    const DIGITAL: Trigger = Trigger::Digital {
        point: 35,
        rapid: true,
    };

    #[test]
    fn switching_trigger_preview_back_keeps_both_edited_banks() {
        let ctx = Context::default();
        let mut edit = ANALOG;
        let active = Value::Trigger(Trigger::Analog { start: 4, end: 90 });
        let preview = EditorOptions::default()
            .with_reading(&active, true)
            .trigger_source;
        let switch = |edit: &mut Trigger, mode| {
            click(&ctx, mode, |ui| trigger(ui, edit, Some(DIGITAL), preview));
        };
        switch(&mut edit, tr("Digital"));
        assert_eq!(edit, DIGITAL);
        let changed = Trigger::Digital {
            point: 80,
            rapid: false,
        };
        edit = changed;
        switch(&mut edit, tr("Analog"));
        assert_eq!(edit, ANALOG);
        switch(&mut edit, tr("Digital"));
        assert_eq!(edit, changed);
    }

    #[test]
    fn refreshed_preview_uses_the_new_reading_instead_of_a_stale_bank() {
        let ctx = Context::default();
        let mut edit = ANALOG;
        let mut switch = |mode, active| {
            click(&ctx, mode, |ui| {
                trigger(ui, &mut edit, Some(DIGITAL), TriggerSource::Preview(active))
            });
        };
        switch(tr("Digital"), ANALOG);
        let refreshed = Trigger::Analog { start: 15, end: 75 };
        switch(tr("Analog"), refreshed);
        assert_eq!(edit, refreshed);
    }

    #[test]
    fn live_trigger_switches_use_the_readings_even_after_loading_a_saved_mode() {
        let ctx = Context::default();
        let mut edit = Trigger::Analog { start: 10, end: 70 };
        click(&ctx, tr("Digital"), |ui| {
            trigger(ui, &mut edit, None, TriggerSource::Draft)
        });
        assert_eq!(
            edit,
            Trigger::Digital {
                point: 10,
                rapid: false
            }
        );

        // The selected profile can start in the opposite mode from the device.
        // A stale edit with this same widget ID cannot override the active bank.
        let live = EditorOptions::default()
            .with_reading(&Value::Trigger(ANALOG), false)
            .trigger_source;
        click(&ctx, tr("Analog"), |ui| {
            trigger(ui, &mut edit, Some(DIGITAL), live)
        });
        assert_eq!(edit, ANALOG);
        click(&ctx, tr("Digital"), |ui| {
            trigger(ui, &mut edit, Some(DIGITAL), live)
        });
        assert_eq!(edit, DIGITAL);
    }

    #[test]
    fn toggling_motors_restores_individual_levels_including_mutes() {
        let ctx = Context::default();
        let original = [0, 2, 5, 6];
        let mut steps = original;
        for expected in [[0; 4], original] {
            click(&ctx, tr("Enabled"), |ui| {
                motors(ui, 0xa4c, &mut steps, None)
            });
            assert_eq!(steps, expected);
        }
    }

    #[test]
    fn trigger_handles_only_accept_primary_drag() {
        crate::ui::test_input::assert_primary_drag(
            [10, 90],
            8.,
            vec2(36., 0.),
            |ui, [start, end]| trigger_range(ui, start, end),
        );
    }

    #[test]
    fn moving_to_a_trigger_after_an_outside_tap_does_not_move_the_handle() {
        use crate::ui::test_input::{drag, frame, handle};
        let ctx = Context::default();
        let (mut start, mut end) = (10, 90);
        let mut draw = |events| {
            frame(&ctx, 540., events, |ui| {
                trigger_range(ui, &mut start, &mut end)
            })
        };
        let at = handle(&draw(vec![]), 8.);
        let outside = pos2(8., at.y + 64.);
        let mut tap = drag(outside, outside, PointerButton::Primary).to_vec();
        tap.push(Event::PointerMoved(at));
        draw(tap);
        assert_eq!((start, end), (10, 90));
    }

    #[test]
    fn dragging_across_a_trigger_range_keeps_the_handle_at_the_press() {
        use crate::ui::test_input::{drag, frame, handle};
        let ctx = Context::default();
        let (mut start, mut end) = (10, 90);
        let mut draw = |events| {
            frame(&ctx, 540., events, |ui| {
                trigger_range(ui, &mut start, &mut end)
            })
        };
        let initial = draw(vec![]);
        let from = handle(&initial, 8.);
        let other = initial
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Circle(c) if c.radius == 8. && c.fill == GREEN && c.center != from => {
                    Some(c.center)
                }
                _ => None,
            })
            .unwrap();
        // Start at the first handle and hide the editor before release.
        let [hover, press, _, release] = drag(from, from, PointerButton::Primary);
        draw(vec![hover, press]);
        frame(&ctx, 540., vec![release], |_| {});
        draw(vec![]);
        // A fresh press begins on the other handle and crosses the midpoint
        // before the next draw.
        let [hover, press, moved, release] =
            drag(other, from + vec2(32., 0.), PointerButton::Primary);
        draw(vec![hover]);
        draw(vec![press, moved]);
        draw(vec![release]);
        assert_eq!(start, 10);
        assert!((11..50).contains(&end));
    }

    #[test]
    fn disabled_trigger_drag_must_restart() {
        crate::ui::test_input::assert_disabled_drag_expires(
            [10, 90],
            8.,
            vec2(36., 0.),
            |ui, [start, end]| trigger_range(ui, start, end),
        );
    }

    #[test]
    fn repeated_trigger_steps_never_move_the_other_handle() {
        use crate::ui::test_input::key;
        for (start, end, which, arrow, expected) in [
            (10, 11, "10", Key::ArrowUp, [10, 11]),
            (10, 11, "11", Key::ArrowDown, [10, 11]),
            (99, 100, "100", Key::ArrowUp, [99, 100]),
            (10, 90, "10", Key::ArrowUp, [11, 90]),
            (10, 90, "90", Key::ArrowDown, [10, 89]),
        ] {
            let ctx = Context::default();
            let mut values = [start, end];
            let mut edits = vec![];
            let mut draw = |events| {
                frame(&ctx, 540., events, |ui| {
                    let before = values;
                    let [start, end] = &mut values;
                    trigger_range(ui, start, end);
                    if completed_edit(ui, ui.id(), before, values).is_some() {
                        edits.push(values);
                    }
                })
            };
            let at = label(&draw(vec![]), which);
            for event in drag(at, at, PointerButton::Primary) {
                draw(vec![event]);
            }
            draw(vec![]);
            draw(vec![key(arrow); 4]);
            draw(vec![]);
            assert_eq!(values, expected);
            let expected_edit = ([start, end] != expected).then_some(expected);
            assert_eq!(edits, expected_edit.as_slice());
        }
    }

    #[test]
    fn trigger_numbers_only_accept_primary_drag() {
        crate::ui::test_input::assert_primary_field([10, 90], "10", |ui, [start, end]| {
            trigger_range(ui, start, end)
        });
    }
}

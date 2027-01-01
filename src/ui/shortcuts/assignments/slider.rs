//! Keep the live hardware baseline separate from an in-progress display
//! value. Only the same uninterrupted gesture may commit that value.
use super::*;
use crate::panels::Field;

pub(super) fn live_dpi(
    ui: &mut Ui,
    id: Id,
    field: &Field,
    before: u16,
    ready: bool,
    known: bool,
    stage_row: bool,
) -> Option<u16> {
    let frame = ui.ctx().cumulative_frame_nr();
    let (pressed, down, released, cancelled) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            edit_cancelled(i),
        )
    });
    // Keep drawing the interactive rail on cancellation so the shared
    // pointer guard releases egui's capture even without a button-up event.
    let enabled = ready && known && ui.is_enabled();
    let accept = enabled && !cancelled;
    let previous = ui
        .data_mut(|d| d.remove_temp::<(u64, u16)>(id))
        .filter(|(last, _)| {
            accept && !pressed && (down || released) && frame.saturating_sub(*last) <= 1
        });
    let mut shown = previous.map_or(before, |(_, dpi)| dpi);
    let widget = ui.push_id(id, |ui| {
        // Lock input, not the ruler painter: the same verified DPI is
        // displayed at the same contrast as the main Sensitivity card.
        if stage_row {
            crate::ui::sensitivity::live_stage(ui, field, &mut shown, enabled, known);
        } else {
            crate::ui::sensitivity::live_preference(ui, field, &mut shown, enabled, known);
        }
    });
    if !accept {
        return None;
    }
    let started = pressed && widget.response.contains_pointer();
    if down {
        // Remember a click even if the slider hasn't moved yet. A new
        // press elsewhere or a missed frame must not resume an old drag.
        if started || previous.is_some() {
            ui.data_mut(|d| d.insert_temp(id, (frame, shown)));
        }
        return None;
    }
    let finished = released && (started || previous.is_some());
    (shown != before && (finished || (!released && non_pointer_edit(ui)))).then_some(shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug)]
    enum Interruption {
        None,
        Skipped,
        Disabled,
        ReadingLost,
        FocusLost,
        DifferentProfile,
        Cancelled,
    }

    #[test]
    fn only_a_continuous_live_slider_drag_commits_on_release() {
        continuous_drag(false);
    }

    #[test]
    fn modern_live_stage_drag_has_the_same_commit_guard() {
        continuous_drag(true);
    }

    #[test]
    fn returning_live_dpi_fields_discard_hidden_text_but_accept_new_steps() {
        use crate::ui::test_input::{activate, button, frame, key};
        let field = crate::panels::sensitivity(PRODUCTS[&0xa8].model).unwrap();
        let step = field.input_step.unwrap_or(field.step as u16);
        for (stage, at) in [(false, vec2(28., 23.)), (true, vec2(60., 34.))] {
            for state in [
                Interruption::None,
                Interruption::Disabled,
                Interruption::Cancelled,
                Interruption::ReadingLost,
                Interruption::Skipped,
            ] {
                for direct in [true, false] {
                    let ctx = Context::default();
                    ctx.enable_accesskit();
                    let mut other = 20_u8;
                    let mut draw = |events, state| {
                        let mut result = (Pos2::ZERO, Id::NULL, None);
                        frame(&ctx, 400., events, |ui| {
                            result.1 = ui
                                .add(numeric_slider(&mut other, 0..=100, |s| {
                                    s.step_by(1.).show_value(false)
                                }))
                                .id;
                            if matches!(state, Interruption::Skipped) {
                                return;
                            }
                            result.0 = ui.next_widget_position() + at;
                            let known = !matches!(state, Interruption::ReadingLost);
                            let ready = !matches!(state, Interruption::Disabled);
                            let id = ui.id().with(("live-dpi", known));
                            result.2 =
                                live_dpi(ui, id, field, 800, ready, known, stage).or(result.2);
                        });
                        result
                    };
                    let normal = Interruption::None;
                    let (pos, neighbor, _) = draw(vec![], normal);
                    draw(vec![Event::PointerMoved(pos)], normal);
                    for pressed in [true, false] {
                        draw(vec![button(pos, PointerButton::Primary, pressed)], normal);
                    }
                    draw(vec![], normal);
                    assert_eq!(draw(vec![Event::Text("1600".into())], normal).2, None);
                    let entry = ctx.memory(Memory::focused).unwrap();
                    if matches!(state, Interruption::None) {
                        assert_eq!(draw(vec![key(Key::Enter)], normal).2, Some(1600));
                    } else {
                        assert_eq!(draw(vec![key(Key::Escape)], state).2, None);
                    }
                    let target = if direct { entry } else { neighbor };
                    let event = activate(target, accesskit::Action::Increment);
                    let dpi = draw(vec![event], normal).2;
                    assert_eq!(
                        dpi,
                        direct.then_some(800 + step),
                        "{stage} {state:?} {direct}"
                    );
                    assert_eq!(other, if direct { 20 } else { 21 });
                }
            }
        }
    }

    #[test]
    fn a_cancelled_live_dpi_touch_does_not_capture_the_next_tap() {
        for stage_row in [false, true] {
            for state in [
                Interruption::None,
                Interruption::ReadingLost,
                Interruption::Disabled,
            ] {
                cancelled_touch(stage_row, state);
            }
        }
    }

    fn cancelled_touch(stage_row: bool, state: Interruption) {
        use crate::ui::test_input::{button, frame, touch};
        let field = crate::panels::sensitivity(PRODUCTS[&0xa8].model).unwrap();
        let ctx = Context::default();
        let render = |events, state| {
            let mut request = None;
            frame(&ctx, 400., events, |ui| {
                let known = !matches!(state, Interruption::ReadingLost);
                let ready = !matches!(state, Interruption::Disabled);
                let id = ui.id().with(("live-dpi", known));
                request = live_dpi(ui, id, field, 800, ready, known, stage_row).or(request);
            });
            request
        };
        let draw = |events| render(events, Interruption::None);
        let start = |at| {
            draw(vec![
                touch(TouchPhase::Start, at),
                Event::PointerMoved(at),
                button(at, PointerButton::Primary, true),
            ])
        };
        let end = |at| {
            draw(vec![
                touch(TouchPhase::End, at),
                button(at, PointerButton::Primary, false),
                Event::PointerGone,
            ])
        };
        let from = pos2(168., if stage_row { 34. } else { 23. });
        let to = from + vec2(100., 0.);
        draw(vec![]);
        assert_eq!(start(from), None);
        assert_eq!(
            draw(vec![touch(TouchPhase::Move, to), Event::PointerMoved(to)]),
            None
        );
        assert_eq!(
            render(
                vec![touch(TouchPhase::Cancel, to), Event::PointerGone],
                state
            ),
            None
        );
        if matches!(state, Interruption::None) {
            assert!(ctx.dragged_id().is_none());
        }
        // Still inside the DPI row, but below the rail and the number field.
        let blank = pos2(300., 56.);
        assert_eq!(start(blank), None);
        assert_eq!(end(blank), None, "stage_row={stage_row}, state={state:?}");
        assert_eq!(start(to), None);
        assert!(end(to).is_some());
    }

    fn continuous_drag(stage_row: bool) {
        let field = crate::panels::sensitivity(PRODUCTS[&0xa8].model).unwrap();
        let y = if stage_row { 34. } else { 23. };
        let start = pos2(168., y);
        let end = pos2(if stage_row { 275. } else { 305. }, y);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        for interruption in [
            Interruption::None,
            Interruption::Skipped,
            Interruption::Disabled,
            Interruption::ReadingLost,
            Interruption::FocusLost,
            Interruption::DifferentProfile,
            Interruption::Cancelled,
        ] {
            let ctx = Context::default();
            let frame = |events, state| {
                let mut request = None;
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        events,
                        focused: !matches!(state, Interruption::FocusLost),
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400., 100.))),
                        ..Default::default()
                    },
                    |ui| {
                        if matches!(state, Interruption::Skipped) {
                            return;
                        }
                        let id = ui
                            .id()
                            .with(matches!(state, Interruption::DifferentProfile));
                        request = live_dpi(
                            ui,
                            id,
                            field,
                            800,
                            !matches!(state, Interruption::Disabled),
                            !matches!(state, Interruption::ReadingLost),
                            stage_row,
                        )
                        .or(request);
                    },
                );
                request
            };
            let ordinary = |events| frame(events, Interruption::None);
            assert_eq!(ordinary(vec![]), None);
            assert_eq!(
                ordinary(vec![Event::PointerMoved(start), button(start, true)]),
                None
            );
            assert_eq!(ordinary(vec![Event::PointerMoved(end)]), None);
            let input = if matches!(interruption, Interruption::Cancelled) {
                vec![crate::ui::test_input::key(Key::Escape)]
            } else {
                vec![]
            };
            assert_eq!(frame(input, interruption), None);
            let commit = ordinary(vec![button(end, false)]);
            assert_eq!(
                commit.is_some(),
                matches!(interruption, Interruption::None),
                "{interruption:?}"
            );
            assert_eq!(ordinary(vec![]), None);
            let outside = pos2(120., 88.);
            assert_eq!(
                ordinary(vec![Event::PointerMoved(outside), button(outside, true)]),
                None
            );
            assert_eq!(ordinary(vec![button(outside, false)]), None);
        }
    }
}

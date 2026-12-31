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
    let (pressed, down, released, focused, keyboard) = ui.input(|i| {
        let keyboard = i.events.iter().any(|e| {
            matches!(
                e,
                Event::Key { pressed: true, .. } | Event::Text(_) | Event::Paste(_) | Event::Cut
            )
        });
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.focused,
            keyboard,
        )
    });
    let enabled = ready && known && ui.is_enabled() && focused;
    let previous = ui
        .data_mut(|d| d.remove_temp::<(u64, u16)>(id))
        .filter(|(last, _)| {
            enabled && !pressed && (down || released) && frame.saturating_sub(*last) <= 1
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
    if !enabled {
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
    (shown != before && (finished || (!released && keyboard))).then_some(shown)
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
    }

    #[test]
    fn only_a_continuous_live_slider_drag_commits_on_release() {
        continuous_drag(false);
    }

    #[test]
    fn modern_live_stage_drag_has_the_same_commit_guard() {
        continuous_drag(true);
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
            assert_eq!(frame(vec![], interruption), None);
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

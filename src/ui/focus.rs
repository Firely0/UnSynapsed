//! Keyboard traversal for the native controls and our painted controls.
//! This only handles input delivered to the application's own window.
use super::*;

#[derive(Clone, Copy, Default)]
struct Mode {
    visible: bool,
    blocked: bool,
    last: Option<Id>,
}

fn key() -> Id {
    Id::new("keyboard-traversal")
}
fn mode(ctx: &Context) -> Mode {
    ctx.data(|m| m.get_temp(key())).unwrap_or_default()
}

pub(super) fn begin(ctx: &Context, enabled: bool, recording: bool) {
    let mut state = mode(ctx);
    state.last = ctx.memory(Memory::focused);
    state.blocked = !enabled || recording || keyboard::listening(ctx) || ctx.input(edit_cancelled);
    if state.blocked {
        ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
        state.visible = false;
    } else {
        ctx.input(|i| {
            for event in &i.events {
                match event {
                    Event::PointerButton { pressed: true, .. } => state.visible = false,
                    Event::Key {
                        key: Key::Tab | Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight,
                        modifiers,
                        pressed: true,
                        ..
                    } if !modifiers.alt && !modifiers.command && !modifiers.ctrl => state.visible = true,
                    _ => {}
                }
            }
        });
    }
    ctx.data_mut(|m| m.insert_temp(key(), state));
}
fn selected(ctx: &Context) -> Option<Response> {
    if !mode(ctx).visible {
        return None;
    }
    let id = ctx.memory(Memory::focused)?;
    ctx.read_response(id).filter(|r| {
        r.enabled() && r.has_focus() && ctx.memory(|m| m.is_above_modal_layer(r.layer_id))
    })
}
pub(super) fn reveal(ui: &Ui) {
    let ctx = ui.ctx();
    if let Some(r) = selected(ctx)
        && r.layer_id == ui.layer_id()
        && (r.gained_focus() || mode(ctx).last != Some(r.id))
        && !ui.clip_rect().contains_rect(r.rect)
        && r.rect.intersects(ui.min_rect())
    {
        r.scroll_to_me(None);
    }
}
pub(super) fn paint(ctx: &Context) {
    let Some(r) = selected(ctx) else { return };
    let rect = r.interact_rect;
    if !rect.is_positive() || ctx.text_edit_focused() {
        return;
    }
    let painter = ctx.layer_painter(r.layer_id);
    for (width, color) in [(3., BLACK), (1.5, GREEN)] {
        painter.rect_stroke(
            rect.expand(1.5),
            4,
            Stroke::new(width, color),
            StrokeKind::Middle,
        );
    }
}
fn owns_arrows(r: &Response, filter: EventFilter) -> bool {
    if !r.enabled() || !r.has_focus() || mode(&r.ctx).blocked {
        return false;
    }
    r.ctx.memory_mut(|m| m.set_focus_lock_filter(r.id, filter));
    if r.gained_focus() {
        r.ctx.request_repaint();
        return false;
    }
    true
}

// Native sliders act on arrows independently of keyboard traversal.
// DragValue consumes Up/Down, so look for those steps in the original input.
pub(super) fn blocked_step(r: &Response) -> bool {
    if !r.changed() || !r.has_focus() {
        return false;
    }
    let blocked = mode(&r.ctx).blocked;
    r.ctx.input(|input| {
        input.raw.events.iter().any(|event| {
            matches!(event, Event::Key {
                key: Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown,
                pressed: true, modifiers, ..
            } if blocked || modifiers.alt || modifiers.command || modifiers.ctrl)
        })
    })
}

/// Rearrange cards only while the layout editor is explicitly active.
/// Keep Tab available for travelling between cards and the toolbar.
pub(super) fn arrange_key(r: &Response) -> Option<Key> {
    if !owns_arrows(
        r,
        EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            ..Default::default()
        },
    ) {
        return None;
    }
    r.ctx.input_mut(|i| {
        [
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowUp,
            Key::ArrowDown,
        ]
        .into_iter()
        .find(|&key| i.consume_key(Modifiers::NONE, key))
    })
}
/// An equalizer band uses vertical arrows. Leave horizontal navigation
/// and modified shortcuts to the rest of the editor.
pub(super) fn band_step(r: &Response) -> i32 {
    if !owns_arrows(
        r,
        EventFilter {
            vertical_arrows: true,
            ..Default::default()
        },
    ) {
        return 0;
    }
    r.ctx.input(|input| {
        let pressed = |arrow| {
            input.events.iter().any(|event| {
                matches!(event, Event::Key {key, modifiers, pressed: true, ..}
                if *key == arrow && modifiers.matches_exact(Modifiers::NONE))
            })
        };
        i32::from(pressed(Key::ArrowUp)) - i32::from(pressed(Key::ArrowDown))
    })
}

/// Horizontal arrows step the focused slider. Tab and vertical arrows
/// continue to traverse controls. Enter never picks the last mouse position.
pub(super) fn adjust(r: &Response, current: f32, low: f32, high: f32, step: f32) -> Option<f32> {
    if !step.is_finite()
        || step <= 0.
        || low >= high
        || !owns_arrows(
            r,
            EventFilter {
                horizontal_arrows: true,
                ..Default::default()
            },
        )
    {
        return None;
    }
    let next = r.ctx.input(|i| {
        if i.modifiers.command || i.modifiers.alt || i.modifiers.ctrl {
            return None;
        }
        let mut next = current;
        for e in &i.events {
            if let Event::Key {
                key,
                modifiers,
                pressed: true,
                ..
            } = e
                && !modifiers.alt
                && !modifiers.command
                && !modifiers.ctrl
            {
                let inc = if modifiers.shift { 10. } else { 1. };
                next = match key {
                    Key::ArrowLeft => next - step * inc,
                    Key::ArrowRight => next + step * inc,
                    Key::Home => low,
                    Key::End => high,
                    _ => continue,
                }
                .clamp(low, high);
            }
        }
        (next != current).then_some(next)
    });
    if next.is_some() {
        r.ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key_event(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            modifiers,
            pressed: true,
            repeat: false,
        }
    }
    #[test]
    fn tab_traversal_and_arrow_stepping_do_not_activate_one_another() {
        let ctx = Context::default();
        let mut show = false;
        let mut n = 25;
        let mut pressed = false;
        for (key, mods, allowed, expected) in [
            (None, Modifiers::NONE, true, 25),
            (Some(Key::Tab), Modifiers::NONE, false, 25),
            (Some(Key::Tab), Modifiers::NONE, true, 25),
            (Some(Key::Space), Modifiers::NONE, true, 25),
            (Some(Key::Tab), Modifiers::NONE, true, 25),
            (Some(Key::ArrowRight), Modifiers::NONE, true, 30),
            (Some(Key::ArrowRight), Modifiers::SHIFT, true, 80),
            (Some(Key::ArrowLeft), Modifiers::ALT, true, 80),
            (Some(Key::Home), Modifiers::NONE, true, 5),
            (Some(Key::End), Modifiers::NONE, true, 100),
            (Some(Key::Tab), Modifiers::NONE, true, 100),
            (Some(Key::Enter), Modifiers::NONE, true, 100),
        ] {
            for phase in 0..3 {
                let mut events = Vec::new();
                if let Some(k) = key
                    && phase != 2
                {
                    let mut e = key_event(k, mods);
                    if let Event::Key { pressed, .. } = &mut e {
                        *pressed = phase == 0;
                    }
                    events.push(e);
                }
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        begin(&ctx, allowed, false);
                        toggle(ui, pos2(20., 10.), "preview", &mut show);
                        slider(ui, pos2(20., 60.), 240., "threshold", &mut n, 5..=100, true);
                        pressed |=
                            hit(ui, rect(Pos2::ZERO, 20., 145., 45., 20.), "action").clicked();
                        paint(&ctx);
                    },
                );
            }
            if !allowed {
                assert!(ctx.memory(Memory::focused).is_none());
            }
            assert_eq!(n, expected, "{key:?}");
        }
        assert!(show);
        assert!(pressed);
    }
    #[test]
    fn captured_or_disabled_arrows_never_edit_an_equalizer_band() {
        for (enabled, captured, modifiers, expected) in [
            (true, false, Modifiers::NONE, 1),
            (false, false, Modifiers::NONE, 0),
            (true, true, Modifiers::NONE, 0),
            (true, false, Modifiers::CTRL, 0),
        ] {
            let ctx = Context::default();
            let mut gain = [0];
            for i in 0..4 {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        events: if i == 3 {
                            vec![key_event(Key::ArrowUp, modifiers)]
                        } else {
                            vec![]
                        },
                        ..Default::default()
                    },
                    |ui| {
                        begin(&ctx, enabled, captured);
                        ctx.memory_mut(|m| m.request_focus(ui.id().with(("frequency", "100 Hz"))));
                        frequency_chart(ui, &[("100 Hz", -9, 9)], &mut gain);
                    },
                );
            }
            assert_eq!(
                gain,
                [expected],
                "enabled={enabled}, captured={captured}, modifiers={modifiers:?}"
            );
        }
    }
    #[test]
    fn native_slider_arrows_respect_key_capture_and_navigation() {
        for key in [Key::ArrowRight, Key::ArrowUp] {
            for (enabled, captured, modifiers) in [
                (true, false, Modifiers::NONE),
                (true, false, Modifiers::ALT),
                (true, true, Modifiers::NONE),
                (false, false, Modifiers::NONE),
            ] {
                let ctx = Context::default();
                let mut n = 25;
                let mut draw = |events| {
                    crate::ui::test_input::frame(&ctx, 360., events, |ui| {
                        begin(&ctx, enabled, captured);
                        let r = if key == Key::ArrowRight {
                            ui.add(numeric_slider(&mut n, 0..=100, |s| s))
                        } else {
                            ui.add(numeric_drag(&mut n, 0..=100, |s| s.speed(1.)))
                        };
                        r.request_focus();
                    });
                };
                draw(vec![]);
                draw(vec![]);
                draw(vec![key_event(key, modifiers)]);
                draw(vec![]);
                assert_eq!(
                    n > 25,
                    enabled && !captured && !modifiers.alt,
                    "{key:?} enabled={enabled} captured={captured} {modifiers:?}"
                );
            }
        }
    }

    #[test]
    fn captured_or_disabled_arrows_never_edit_the_focused_slider() {
        let ctx = Context::default();
        let mut value = 10;
        for i in 0..6 {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events: if i >= 4 {
                        vec![key_event(Key::ArrowRight, Modifiers::NONE)]
                    } else {
                        vec![]
                    },
                    ..Default::default()
                },
                |ui| {
                    begin(&ctx, i != 5, i == 4);
                    ctx.memory_mut(|m| m.request_focus(ui.id().with("timer")));
                    slider(ui, pos2(50., 50.), 240., "timer", &mut value, 1..=15, true);
                },
            );
        }
        assert_eq!(value, 10);
    }
}

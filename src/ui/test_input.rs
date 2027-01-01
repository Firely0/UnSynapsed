//! Input events for offscreen editor tests.
use eframe::egui::*;

pub(super) fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

pub(super) fn drag(from: Pos2, to: Pos2, mouse_button: PointerButton) -> [Event; 4] {
    [
        Event::PointerMoved(from),
        button(from, mouse_button, true),
        Event::PointerMoved(to),
        button(to, mouse_button, false),
    ]
}

pub(super) fn key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

pub(super) fn touch(phase: TouchPhase, pos: Pos2) -> Event {
    Event::Touch {
        device_id: TouchDeviceId(1),
        id: TouchId(1),
        phase,
        pos,
        force: None,
    }
}

pub(super) fn activate(id: Id, action: accesskit::Action) -> Event {
    Event::AccessKitActionRequest(accesskit::ActionRequest {
        action,
        target_node: id.accesskit_id(),
        target_tree: accesskit::TreeId::ROOT,
        data: None,
    })
}

pub(super) fn interruptions(pos: Pos2) -> [Vec<Event>; 3] {
    [
        vec![key(Key::Escape)],
        vec![Event::WindowFocused(false), Event::WindowFocused(true)],
        vec![
            button(pos, PointerButton::Secondary, true),
            button(pos, PointerButton::Secondary, false),
        ],
    ]
}

// egui's dragged_by(Primary) only checks the current button state. A
// secondary drag can already have capture when the primary press arrives.
pub(super) fn mixed_drag(start: Pos2, end: Pos2) -> [Event; 7] {
    let middle = start.lerp(end, 0.5);
    [
        Event::PointerMoved(start),
        button(start, PointerButton::Secondary, true),
        Event::PointerMoved(middle),
        button(middle, PointerButton::Primary, true),
        Event::PointerMoved(end),
        button(end, PointerButton::Primary, false),
        button(end, PointerButton::Secondary, false),
    ]
}

pub(super) fn frame(
    ctx: &Context,
    width: f32,
    events: Vec<Event>,
    draw: impl FnMut(&mut Ui),
) -> FullOutput {
    super::offscreen_frame(
        ctx,
        RawInput {
            focused: events
                .iter()
                .rev()
                .find_map(|event| match event {
                    Event::WindowFocused(focused) => Some(*focused),
                    _ => None,
                })
                .unwrap_or(true),
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 800.))),
            ..Default::default()
        },
        draw,
    )
}

#[track_caller]
pub(super) fn handle(frame: &FullOutput, radius: f32) -> Pos2 {
    frame
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Circle(c) if c.fill == super::style::GREEN && c.radius == radius => {
                Some(c.center)
            }
            _ => None,
        })
        .expect("missing drag handle")
}

#[track_caller]
pub(super) fn label(frame: &FullOutput, name: &str) -> Pos2 {
    frame
        .shapes
        .iter()
        .rev()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == name => Some(t.visual_bounding_rect().center()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing label {name}"))
}

/// A final move can arrive with the release, especially on a busy frame.
#[track_caller]
pub(super) fn assert_handle_drag<T: Clone + PartialEq>(
    original: T,
    delta: Vec2,
    locate: impl Fn(&FullOutput) -> Pos2,
    editor: impl Fn(&mut Ui, &mut T),
) {
    check_drag(original.clone(), delta, &locate, &editor);
    let finish = |together| {
        let ctx = Context::default();
        let mut value = original.clone();
        let draw = |v: &mut T, events| frame(&ctx, 540., events, |ui| editor(ui, v));
        let from = locate(&draw(&mut value, vec![]));
        let [hover, press, moved, release] = drag(from, from + delta, PointerButton::Primary);
        draw(&mut value, vec![hover, press]);
        draw(&mut value, vec![Event::PointerMoved(from + delta * 0.5)]);
        if together {
            draw(&mut value, vec![moved, release, Event::PointerMoved(from)]);
        } else {
            draw(&mut value, vec![moved]);
            draw(&mut value, vec![release]);
        }
        value
    };
    assert!(
        finish(true) == finish(false),
        "lost the final pointer position"
    );
}

/// Drag the first active green handle by the same distance with each
/// button. Include an ordinary drag to prove the hit target is correct.
#[track_caller]
pub(super) fn assert_primary_drag<T: Clone + PartialEq>(
    original: T,
    radius: f32,
    delta: Vec2,
    editor: impl Fn(&mut Ui, &mut T),
) {
    assert_handle_drag(original, delta, |frame| handle(frame, radius), editor);
}

#[track_caller]
pub(super) fn assert_primary_field<T: Clone + PartialEq>(
    original: T,
    name: &str,
    editor: impl Fn(&mut Ui, &mut T),
) {
    check_drag(original, vec2(36., 0.), |frame| label(frame, name), editor);
}

#[track_caller]
fn check_drag<T: Clone + PartialEq>(
    original: T,
    delta: Vec2,
    from: impl Fn(&FullOutput) -> Pos2,
    editor: impl Fn(&mut Ui, &mut T),
) {
    let ctx = Context::default();
    let mut value = original.clone();
    let draw = |value: &mut T, events| frame(&ctx, 540., events, |ui| editor(ui, value));
    let start = from(&draw(&mut value, vec![]));
    let end = start + delta;
    for event in mixed_drag(start, end) {
        draw(&mut value, vec![event]);
        assert!(value == original, "secondary drag with a primary press");
    }
    let midway = start.lerp(end, 0.5);
    let [hover, press, moved, _] = drag(start, midway, PointerButton::Primary);
    draw(&mut value, vec![hover, press]);
    draw(&mut value, vec![moved]);
    let held = value.clone();
    for event in [
        button(midway, PointerButton::Secondary, true),
        Event::PointerMoved(end),
        button(end, PointerButton::Primary, false),
        button(end, PointerButton::Secondary, false),
    ] {
        draw(&mut value, vec![event]);
        assert!(value == held, "primary drag interrupted by a second button");
    }

    for button in [
        PointerButton::Secondary,
        PointerButton::Middle,
        PointerButton::Primary,
    ] {
        let ctx = Context::default();
        let mut value = original.clone();
        let draw = |value: &mut T, events| frame(&ctx, 540., events, |ui| editor(ui, value));
        let from = from(&draw(&mut value, vec![]));
        assert!(value == original);
        for event in drag(from, from + delta, button) {
            draw(&mut value, vec![event]);
            if button != PointerButton::Primary {
                assert!(value == original, "{button:?}");
            }
        }
        assert_eq!(
            value != original,
            button == PointerButton::Primary,
            "{button:?}"
        );
    }
}

/// Re-enabling a busy panel must not reattach a held pointer to its old edit.
#[track_caller]
pub(super) fn assert_disabled_drag_expires<T: Clone + PartialEq + std::fmt::Debug>(
    mut value: T,
    radius: f32,
    delta: Vec2,
    editor: impl Fn(&mut Ui, &mut T),
) {
    let ctx = Context::default();
    let first = frame(&ctx, 540., vec![], |ui| editor(ui, &mut value));
    let from = handle(&first, radius);
    let [hover, press, moved, release] = drag(from, from + delta, PointerButton::Primary);
    frame(&ctx, 540., vec![hover, press], |ui| editor(ui, &mut value));
    let held = value.clone();
    frame(&ctx, 540., vec![moved], |ui| {
        ui.disable();
        editor(ui, &mut value);
    });
    assert_eq!(value, held);
    for event in [Event::PointerMoved(from + delta), release] {
        frame(&ctx, 540., vec![event], |ui| editor(ui, &mut value));
        assert_eq!(value, held);
    }
    for event in drag(from, from + delta, PointerButton::Primary) {
        frame(&ctx, 540., vec![event], |ui| editor(ui, &mut value));
    }
    assert_ne!(value, held);
}

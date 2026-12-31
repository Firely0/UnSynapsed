use super::*;
use eframe::egui::Event;

fn choices(ticket: u64) -> [Choice; 3] {
    [(1, Some(ticket)), (2, Some(2)), (3, None)].map(|(i, ticket)| Choice {
        key: format!("lamp-{i}"),
        label: format!("Twin · 1234 · 192.168.1.{i}"),
        ticket,
    })
}

fn draw(
    ctx: &Context,
    editor: &mut Editor,
    ticket: u64,
    events: Vec<Event>,
) -> (FullOutput, Option<Request>) {
    let mut start = None;
    let output = crate::ui::offscreen_frame(
        ctx,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(440., 1800.))),
            events,
            ..Default::default()
        },
        |ui| start = editor.draw(ui, &choices(ticket)),
    );
    (output, start)
}

fn click(
    ctx: &Context,
    editor: &mut Editor,
    label: &str,
    ticket_at_release: u64,
) -> Option<Request> {
    let mut rect = Rect::NOTHING;
    for _ in 0..2 {
        let (frame, start) = draw(ctx, editor, 1, vec![]);
        assert!(start.is_none());
        rect = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {label}"));
    }
    let pos = rect.center();
    let event = |pressed| {
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]
    };
    assert!(draw(ctx, editor, 1, event(true)).1.is_none());
    draw(ctx, editor, ticket_at_release, event(false)).1
}

#[test]
fn opening_ambient_and_selecting_a_light_never_grant_screen_access() {
    let ctx = Context::default();
    let mut editor = Editor::default();
    let rows = choices(1);
    assert!(click(&ctx, &mut editor, tr("Start Ambient"), 1).is_none());
    assert!(click(&ctx, &mut editor, &rows[2].label, 1).is_none());
    assert!(editor.selected.is_empty());
    for row in &rows[..2] {
        assert!(click(&ctx, &mut editor, &row.label, 1).is_none());
    }
    assert_eq!(editor.selected.len(), 2);
    // Only the second light remains available after a reconnect. Even that
    // light requires a fresh click with the changed group in view.
    assert!(click(&ctx, &mut editor, tr("Start Ambient"), 4).is_none());
    assert_eq!(editor.selected, BTreeMap::from([("lamp-2".to_string(), 2)]));
    assert!(click(&ctx, &mut editor, &rows[0].label, 1).is_none());
    let request = click(&ctx, &mut editor, tr("Start Ambient"), 1).unwrap();
    assert!(request.spatial);
    assert_eq!(request.region, [0, 0, 100, 100]);
    assert_eq!(request.rate.fps(), 5);
    assert_ne!(
        request.display,
        crate::catalog::scenes::AmbientDisplay::Default
    );
    editor.clear();
    assert!(editor.selected.is_empty());
}

#[test]
fn region_identity_and_cancel_stay_visible_without_a_real_capture_in_each_language() {
    use crate::{
        catalog::scenes::{AmbientDisplay, Monitor},
        studio::ambient::Rate,
    };
    let original = Language::current();
    let ctx = Context::default();
    for &language in Language::ALL {
        language.activate();
        crate::ui::configure_fonts(&ctx);
        let mut editor = Editor::default();
        let (form, request) = draw(&ctx, &mut editor, 1, vec![]);
        assert!(request.is_none());
        let has = |frame: &FullOutput, label: &str| {
            frame
                .shapes
                .iter()
                .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text().contains(label)))
        };
        for text in [
            tr(ELIGIBLE),
            tr(PRIVACY),
            tr("Start Ambient"),
            "192.168.1.2",
        ] {
            assert!(has(&form, text), "{language:?} {text}");
        }
        for (streaming, stopping) in [(false, false), (true, false), (true, true)] {
            let current = Status {
                request: Request {
                    display: AmbientDisplay::Native(Monitor::simulated(7, true, [1600, 900])),
                    region: [5, 10, 30, 50],
                    rate: Rate::TEN,
                    spatial: true,
                    tuning: Default::default(),
                },
                streaming,
                stopping,
            };
            let running = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(320.);
                assert!(!status(
                    ui,
                    current,
                    choices(1).into_iter().take(2).map(|c| c.label)
                ));
            });
            for text in [
                tr("Stop Ambient"),
                "1600",
                "X 5%",
                "Y 10%",
                "192.168.1.1",
                "192.168.1.2",
            ] {
                assert!(has(&running, text), "{language:?} {text}");
            }
            assert!(!has(&running, "192.168.1.3"));
        }
    }
    original.activate();
}

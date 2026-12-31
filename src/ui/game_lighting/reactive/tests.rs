//! Synthetic workspace, scripted queue and one ephemeral localhost registration.
use super::*;
use crate::{
    catalog::scenes::Panel,
    chroma::{
        reactive::Player,
        testing::{send, with_reactive_client},
    },
    worker::{Worker, script::Script},
};

const BOARD: u16 = 0x026c;
const POINTER: u16 = 0x008a;

fn setup(ctx: &Context, feed: &Feed, id: u64) -> (App, Script) {
    let mut app = App::workspace(ctx);
    let (worker, script) = Worker::scripted();
    app.worker = worker;
    let _ = app.worker.chroma.set(feed.clone());
    app.hardware.inventory_current = true;
    app.devices.game_lighting = true;
    app.page = Screen::LightingSettings;
    let light = Unit::new(BOARD, b"output", 1);
    let source = Unit::new(POINTER, b"source", 2);
    for unit in [light, source, Unit::new(0x00b9, b"radio", 3)] {
        app.hardware.connected.push(unit.pid);
        app.hardware.arrivals.insert(unit.pid, unit);
        #[cfg(windows)]
        app.hardware
            .owners
            .insert(unit.pid, crate::catalog::dynamic_lighting::Owner::App);
    }
    app.studio
        .test_panel(BOARD, light, Panel::ambient_sample(BOARD, 5, 1, true));
    let inputs = app.reactive_inputs();
    assert_eq!(inputs.len(), 2);
    let input = inputs.iter().find(|(i, _)| i.unit == source).unwrap().0;
    assert!(selected(&input.clear()).is_none());
    let keyboard = inputs.iter().find(|(i, _)| i.unit == light).unwrap().0;
    assert!(selected(&keyboard.clear()).is_none());
    assert_eq!(app.reactive_outputs(Kind::Keyboard.bit()).len(), 1);
    assert!(app.reactive_outputs(0).is_empty());
    app.game_lights.reactive = Choice {
        client: Some(id),
        input: Some(input),
        keys: Some(Keys::Mouse {
            model: POINTER,
            buttons: [trigger::MouseButton::Back].into(),
        }),
        output: Some(light),
        ..Default::default()
    };
    (app, script)
}

fn draw(
    app: &mut App,
    ctx: &Context,
    feed: &Feed,
    events: Vec<Event>,
    label: &str,
) -> Option<Pos2> {
    let clients = feed
        .applications()
        .iter()
        .map(Candidate::from)
        .collect::<Vec<_>>();
    let output = crate::ui::offscreen_frame(
        ctx,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(284., 1200.))),
            events,
            ..Default::default()
        },
        |ui| {
            app.poll_game_reactive(ctx, true);
            app.game_reactive(ui, feed, &clients);
        },
    );
    output.shapes.iter().find_map(|s| {
        let Shape::Text(t) = &s.shape else {
            return None;
        };
        (t.galley.text() == tr(label)
            && !t.galley.elided
            && s.clip_rect
                .expand(1.)
                .contains_rect(t.visual_bounding_rect()))
        .then(|| t.visual_bounding_rect().center())
    })
}

fn click(app: &mut App, ctx: &Context, feed: &Feed, label: &str) -> bool {
    draw(app, ctx, feed, vec![], label);
    let Some(pos) = draw(app, ctx, feed, vec![], label) else {
        return false;
    };
    for pressed in [true, false] {
        draw(
            app,
            ctx,
            feed,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ],
            label,
        );
    }
    true
}

#[test]
fn every_language_can_grant_and_stop_without_any_implicit_subscription() {
    let old = Language::current();
    let mut missing = Vec::new();
    with_reactive_client(BOARD, |feed, port, id| {
        for &language in Language::ALL {
            language.activate();
            send(port, "PUT", "/chromasdk/heartbeat", &serde_json::json!({}));
            let ctx = Context::default();
            crate::ui::style::configure(&ctx);
            let (mut app, script) = setup(&ctx, feed, id);
            draw(&mut app, &ctx, feed, vec![], BEGIN);
            assert!(script.next_request().is_none());
            assert!(app.game_lights.reactive.running.is_none());
            if !click(&mut app, &ctx, feed, BEGIN) || app.game_lights.reactive.running.is_none() {
                missing.push((language, BEGIN));
                continue;
            }
            let ticket = Player::new(script.take_reactive());
            assert!(ticket.valid(|_| true) && !ticket.started());
            if !click(&mut app, &ctx, feed, "Stop") || ticket.valid(|_| true) {
                missing.push((language, "Stop"));
            }
            assert!(script.next_request().is_none());
            assert!(!feed.snapshot().active());
        }
    });
    old.activate();
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn disabling_the_service_leaving_settings_or_substituting_either_device_cancels_the_ticket() {
    with_reactive_client(BOARD, |feed, _, id| {
        for change in 0..7 {
            let ctx = Context::default();
            let (mut app, script) = setup(&ctx, feed, id);
            assert!(click(&mut app, &ctx, feed, BEGIN));
            let player = Player::new(script.take_reactive());
            assert!(player.valid(|_| true));
            match change {
                0 => app.page = Screen::Pairing,
                1 => app.devices.game_lighting = false,
                2 => {
                    app.hardware
                        .arrivals
                        .insert(POINTER, Unit::new(POINTER, b"source", 4));
                }
                3 => {
                    app.hardware
                        .arrivals
                        .insert(BOARD, Unit::new(BOARD, b"output", 4));
                }
                4 => app.clear_button_playback(),
                5 => {
                    app.hardware
                        .lighting_excluded
                        .insert(app.hardware.arrivals[&POINTER].folder());
                }
                _ => {}
            }
            let events = if change == 6 {
                vec![Event::WindowFocused(false), Event::WindowFocused(true)]
            } else {
                vec![]
            };
            draw(&mut app, &ctx, feed, events, BEGIN);
            assert!(!player.valid(|_| true));
            assert!(app.game_lights.reactive.running.is_none());
            assert!(script.next_request().is_none());
        }
    });
}

use super::*;
use crate::studio::{
    Kind, Layer, Timeline, Trigger,
    trigger::{Edge, Stop},
};

const SOURCE: u16 = 0x26c;
const OUT: Output = Output::Dock;
const PERMISSION: &str = "Use these controls for this playback only";

fn setup(ctx: &Context) -> (App, Program, crate::worker::script::Script) {
    let (mut app, script) = App::scripted(ctx);
    let unit = Unit::new(SOURCE, b"source", 1);
    app.hardware.connected.push(SOURCE);
    app.hardware.arrivals.insert(SOURCE, unit);
    app.studio
        .test_panel(SOURCE, unit, Panel::ambient_sample(SOURCE, 5, 1, true));
    let mut layer = Layer::new(Kind::Reactive, 4000);
    layer.target = Some(OUT);
    let keys = trigger::keyboard_keys(SOURCE, 1).unwrap();
    layer.motion.trigger = Some(Trigger::Input {
        keys: Keys::Linked {
            model: SOURCE,
            selection: Selection {
                layout: 1,
                cells: keys[&4].clone(),
            },
        },
        edge: Edge::Press,
        stop: Stop::End,
    });
    (
        app,
        Program::Layers(Timeline {
            layers: vec![layer],
            ..Default::default()
        }),
        script,
    )
}

fn draw(
    app: &mut App,
    ctx: &Context,
    program: &Program,
    events: Vec<Event>,
) -> (bool, Option<Pos2>) {
    let plan = Plan::resolve(app, program, &[OUT]);
    let scope = Id::new(("test-buttons", &plan));
    let mut enabled = false;
    let output = crate::ui::offscreen_frame(
        ctx,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(344., 760.))),
            events,
            ..Default::default()
        },
        |ui| {
            let approved = plan.confirm(app, ui, scope, program);
            enabled = plan.enabled(OUT, approved);
        },
    );
    let at = output.shapes.iter().find_map(|s| {
        let Shape::Text(t) = &s.shape else {
            return None;
        };
        (t.galley.text() == tr(PERMISSION)
            && !t.galley.elided
            && s.clip_rect
                .expand(1.)
                .contains_rect(t.visual_bounding_rect()))
        .then(|| t.visual_bounding_rect().center())
    });
    (enabled, at)
}

fn approve(app: &mut App, ctx: &Context, program: &Program, pos: Pos2) -> bool {
    for pressed in [true, false] {
        draw(
            app,
            ctx,
            program,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
    draw(app, ctx, program, vec![]).0
}

#[test]
fn source_consent_remains_visible_and_off_until_checked_in_every_language() {
    let old = Language::current();
    let mut missing = Vec::new();
    for &language in Language::ALL {
        language.activate();
        let ctx = Context::default();
        crate::ui::style::configure(&ctx);
        let (mut app, program, _script) = setup(&ctx);
        draw(&mut app, &ctx, &program, vec![]);
        let (ready, at) = draw(&mut app, &ctx, &program, vec![]);
        if ready || !at.is_some_and(|pos| approve(&mut app, &ctx, &program, pos)) {
            missing.push(language);
        }
        assert!(app.pending.is_none() && app.studio.buttons.playback.is_empty());
    }
    old.activate();
    assert_eq!(missing, vec![]);
}

#[test]
fn close_revokes_queued_button_playback_before_the_next_focus_poll() {
    for (hide, exit) in [(true, false), (false, false), (true, true)] {
        let ctx = Context::default();
        let (mut app, program, script) = setup(&ctx);
        app.tray = Some(crate::tray::Tray::mock(&ctx, hide, exit));
        app.online = true;
        app.pid = DOCK;
        app.snap.slot = 1;
        app.hardware.connected.push(DOCK);
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"dock", 1));
        draw(&mut app, &ctx, &program, vec![]);
        let (_, at) = draw(&mut app, &ctx, &program, vec![]);
        assert!(approve(&mut app, &ctx, &program, at.unwrap()));
        let plan = Plan::resolve(&app, &program, &[OUT]);
        plan.start(&mut app, &ctx, "Reactive", &program, vec![OUT], true);
        let Some((_, Job::Scene(group, _), _)) = script.next_request() else {
            panic!("expected a queued scene")
        };
        assert!(group.check_buttons(|_| true).is_ok());
        if exit {
            app.poll_tray(&ctx);
        } else {
            app.close_window(&ctx);
        }
        assert_eq!(app.exit_after_io, exit || !hide);
        assert!(group.check_buttons(|_| true).is_err());
    }
}

#[test]
fn studio_apply_waits_for_the_same_confirmation_as_play() {
    let ctx = Context::default();
    let (mut app, program, script) = setup(&ctx);
    app.online = true;
    app.pid = DOCK;
    app.snap.slot = 1;
    app.hardware.connected.push(DOCK);
    app.hardware
        .arrivals
        .insert(DOCK, Unit::new(DOCK, b"dock", 1));
    let frame = |app: &mut App, events| {
        let mut ready = false;
        let output = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 900.))),
                events,
                ..Default::default()
            },
            |ui| {
                ready = app.studio_apply(ui.ctx(), "Linked", Some(&program)).ready;
                app.scene_play_controls(ui, "Linked", &program, None);
            },
        );
        let at = output.shapes.iter().find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == tr(PERMISSION) => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        });
        (ready, at)
    };
    frame(&mut app, vec![]);
    let (ready, at) = frame(&mut app, vec![]);
    assert!(!ready);
    let pos = at.expect("the source confirmation");
    for pressed in [true, false] {
        let click = Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        frame(&mut app, vec![Event::PointerMoved(pos), click]);
    }
    assert!(frame(&mut app, vec![]).0);
    let apply = app.studio_apply(&ctx, "Linked", Some(&program));
    app.apply_studio(&ctx, "Linked", &program, apply);
    let Some((_, Job::Scene(group, _), _)) = script.next_request() else {
        panic!("expected a queued scene")
    };
    assert!(group.targets.keys().eq([&OUT]));
    assert!(group.check_buttons(|_| true).is_ok());
}

#[test]
fn source_grant_drops_on_blur_replug_or_even_a_same_name_layer_edit() {
    let ctx = Context::default();
    let (mut app, mut program, _script) = setup(&ctx);
    let check = |app: &mut App, program: &Program| {
        draw(app, &ctx, program, vec![]);
        let (ready, pos) = draw(app, &ctx, program, vec![]);
        assert!(!ready && approve(app, &ctx, program, pos.unwrap()));
    };
    check(&mut app, &program);
    assert!(
        !draw(
            &mut app,
            &ctx,
            &program,
            vec![Event::WindowFocused(false), Event::WindowFocused(true)]
        )
        .0
    );
    check(&mut app, &program);
    let Program::Layers(t) = &mut program else {
        unreachable!()
    };
    t.layers[0].opacity = 85;
    check(&mut app, &program);
    let replacement = Unit::new(SOURCE, b"source", 2);
    app.hardware.arrivals.insert(SOURCE, replacement);
    let unavailable = Plan::resolve(&app, &program, &[OUT, Output::Mouse]);
    assert!(!unavailable.enabled(OUT, true));
    assert!(unavailable.enabled(Output::Mouse, false));
    app.studio.test_panel(
        SOURCE,
        replacement,
        Panel::ambient_sample(SOURCE, 5, 1, true),
    );
    assert!(!draw(&mut app, &ctx, &program, vec![]).0);
    let Program::Layers(t) = program else {
        unreachable!()
    };
    let dir = tempfile::tempdir().unwrap();
    app.test_desktop(&dir);
    app.save_test_timeline("Linked", t);
    assert!(!app.room_scenes().contains_key("Linked"));
}

#[test]
fn mapped_sources_have_no_nonkeys_or_lighting_only_cells() {
    assert!(all_keys(0x0007, 0).is_none());
    let Keys::Linked { model, selection } = all_keys(SOURCE, 1).unwrap() else {
        unreachable!()
    };
    let map = crate::studio::layout::find(model, selection.layout).unwrap();
    assert!(selection.cells.len() > 40);
    for cell in map.visible() {
        assert_eq!(
            selection.cells.contains(&cell.id),
            cell.key
                .is_some_and(crate::catalog::onboard::output::supports)
        );
    }
}

#[test]
fn mouse_link_approval_needs_a_current_managed_usb_source_and_button_list() {
    let ctx = Context::default();
    let (mut app, mut program, _script) = setup(&ctx);
    let source = Unit::new(0x008a, b"direct", 4);
    let radio = Unit::new(0x00b9, b"radio", 7);
    for unit in [source, radio] {
        app.hardware.connected.push(unit.pid);
        app.hardware.arrivals.insert(unit.pid, unit);
    }
    let change = |program: &mut Program, button| {
        let Program::Layers(t) = program else {
            unreachable!()
        };
        t.layers[0].motion.trigger = Some(Trigger::Input {
            keys: Keys::Mouse {
                model: source.pid,
                buttons: [button].into(),
            },
            edge: Edge::Press,
            stop: Stop::End,
        });
    };
    change(&mut program, trigger::MouseButton::Back);
    assert_eq!(app.scene_mice(), [source.pid]);
    draw(&mut app, &ctx, &program, vec![]);
    let (ready, pos) = draw(&mut app, &ctx, &program, vec![]);
    assert!(!ready && approve(&mut app, &ctx, &program, pos.unwrap()));
    change(&mut program, trigger::MouseButton::Left);
    assert!(!draw(&mut app, &ctx, &program, vec![]).0);
    let live = |app: &App| Plan::resolve(app, &program, &[OUT]).enabled(OUT, true);
    assert!(live(&app));
    app.hardware.lighting_excluded.insert(source.folder());
    assert!(!live(&app) && app.scene_mice().is_empty());
    app.hardware.lighting_excluded.clear();
    app.hardware.lighting_disabled = true;
    assert!(!live(&app) && app.scene_mice().is_empty());
    app.hardware.lighting_disabled = false;
    app.hardware
        .arrivals
        .insert(source.pid, Unit::paired(source.pid, b"other"));
    assert!(!live(&app) && app.scene_mice().is_empty());
    assert!(app.pending.is_none() && app.studio.buttons.playback.is_empty());
}

//! Offscreen title-bar actions exercise the same exit flow as the tray.
use super::*;
use crate::tray::Tray;

#[derive(Clone, Copy)]
enum Action {
    Title(usize, bool),
    Quit,
}

const AT: Pos2 = pos2(28., 22.);

fn frame(ctx: &Context, app: &mut App, action: Action, events: Vec<Event>) -> FullOutput {
    offscreen_frame(
        ctx,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(350., 265.))),
            events,
            ..Default::default()
        },
        |ui| match action {
            Action::Title(i, max) => {
                app.window_button(
                    hit(
                        ui,
                        Rect::from_center_size(AT, vec2(46., 38.)),
                        ("window", i),
                    ),
                    i,
                    max,
                );
            }
            Action::Quit => app.quit_button(ui),
        },
    )
}

fn click(
    ctx: &Context,
    app: &mut App,
    action: Action,
    pos: Pos2,
    button: PointerButton,
) -> FullOutput {
    frame(ctx, app, action, vec![Event::PointerMoved(pos)]);
    let pointer = |pressed| Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(ctx, app, action, vec![pointer(true)]);
    frame(ctx, app, action, vec![pointer(false)])
}

fn quit_label(frame: &FullOutput) -> Rect {
    frame
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == tr("Quit UnSynapsed") => {
                assert!(!t.galley.elided);
                Some(t.visual_bounding_rect())
            }
            _ => None,
        })
        .expect("a visible Quit action")
}

#[test]
fn accessible_labels_follow_the_actual_tray_host_and_maximized_state() {
    for (index, max, available, exit, name) in [
        (0, false, true, false, "Minimize window"),
        (1, false, false, false, "Maximize window"),
        (1, true, false, false, "Restore window"),
        (
            2,
            false,
            true,
            false,
            if cfg!(target_os = "macos") {
                "Hide window"
            } else {
                "Hide to tray"
            },
        ),
        (2, false, false, false, "Quit UnSynapsed"),
        (2, false, true, true, "Quit UnSynapsed"),
    ] {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.tray = Some(Tray::mock(&ctx, available, exit));
        let action = Action::Title(index, max);
        frame(&ctx, &mut app, action, vec![]);
        let out = click(&ctx, &mut app, action, AT, PointerButton::Primary);
        assert!(
            out.platform_output.events.iter().any(|e| {
                let info = e.widget_info();
                info.typ == WidgetType::Button && info.label.as_deref() == Some(tr(name))
            }),
            "{name} {:?}",
            out.platform_output.events
        );
        assert!(!app.closing && !app.exit_after_io);
    }
}

#[test]
fn title_bar_quit_protects_unsaved_assignments_without_hiding() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.tray = Some(Tray::mock(&ctx, true, false));
    app.page = Screen::Customize;
    app.desk.assignment = true;
    app.desk.changes.note(&app.action, None, true, true);
    let action = Action::Title(2, false);
    frame(&ctx, &mut app, action, vec![]);
    click(&ctx, &mut app, action, AT, PointerButton::Secondary);
    frame(&ctx, &mut app, action, vec![]);
    let pos = quit_label(&frame(&ctx, &mut app, action, vec![])).center();
    click(&ctx, &mut app, action, pos, PointerButton::Primary);
    assert!(!app.closing && app.confirming_exit() && app.assignment_pending());
    assert!(app.desk.changes.asking());
}

#[test]
fn quit_waits_for_accepted_work_and_keeps_a_macro_draft() {
    for dirty in [false, true] {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        app.tray = Some(Tray::mock(&ctx, true, false));
        if dirty {
            app.seq.steps.push(Step::Delay(100));
        }
        app.send(Job::StopPairing);
        let (id, Job::StopPairing, _) = script.next_request().unwrap() else {
            panic!("missing work")
        };
        let pos = quit_label(&frame(&ctx, &mut app, Action::Quit, vec![])).center();
        click(&ctx, &mut app, Action::Quit, pos, PointerButton::Primary);
        assert!(!app.closing && app.exit_after_io);
        assert_eq!(app.pending, Some(id));
        script.deliver(Some(id), Reply::Acknowledged);
        app.replies();
        let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
        assert_eq!(app.closing, !dirty);
        assert_eq!(app.confirming_exit(), dirty);
        assert_eq!(app.dirty(), dirty);
        assert!(app.tray.is_some());
    }
}

#[test]
fn quit_is_reachable_in_each_language_without_a_tray() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    for &lang in Language::ALL {
        lang.activate();
        configure(&ctx);
        let r = quit_label(&frame(&ctx, &mut app, Action::Quit, vec![]));
        assert!(r.left() >= 0. && r.right() <= 350., "{lang:?} {r:?}");
    }
    Language::English.activate();
    assert!(!app.closing && !app.exit_after_io);
}

//! Offscreen controls and synthetic playback only.
use super::*;
use crate::{catalog::levels::outputs::Output, worker::script::Script};

type Start = (Key, Mode, bool);

fn list() -> List {
    List {
        active: [1; 32],
        available: vec![
            Output {
                key: [1; 32],
                pid: None,
                blade: None,
                label: "Speakers".to_owned(),
            },
            Output {
                key: [2; 32],
                pid: None,
                blade: None,
                label: "Speakers (2)".to_owned(),
            },
        ],
    }
}

pub(super) fn setup() -> (App, Context, Script) {
    let ctx = Context::default();
    crate::ui::style::configure(&ctx);
    let mut app = App::workspace(&ctx);
    let (worker, script) = Worker::scripted();
    app.worker = worker;
    app.page = Screen::LightingSettings;
    app.devices.game_lighting = false;
    (app, ctx, script)
}

fn live(mode: Mode, sounding: bool) -> Status {
    Status::Live {
        signal: Signal::synthetic(mode, 0.22, std::array::from_fn(|i| 2 * i as u8 % 61)),
        sounding,
    }
}

fn draw(
    app: &mut App,
    ctx: &Context,
    input: RawInput,
    starts: &mut Vec<Start>,
    label: &str,
) -> Option<Pos2> {
    let frame = crate::ui::offscreen_frame(
        ctx,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(284., 1600.))),
            ..input
        },
        |ui| {
            app.poll_meter(ctx);
            app.meter_options(ui, |key, mode, network| {
                starts.push((key, mode, network));
                Ok(Session::simulated(live(mode, true)))
            });
        },
    );
    frame.shapes.iter().find_map(|s| {
        let Shape::Text(t) = &s.shape else {
            return None;
        };
        (t.galley.text() == label
            && !t.galley.elided
            && s.clip_rect
                .expand(1.)
                .contains_rect(t.visual_bounding_rect()))
        .then(|| t.visual_bounding_rect().center())
    })
}

fn click(app: &mut App, ctx: &Context, starts: &mut Vec<Start>, label: &str) -> bool {
    draw(app, ctx, RawInput::default(), starts, label);
    let Some(at) = draw(app, ctx, RawInput::default(), starts, label) else {
        return false;
    };
    for pressed in [true, false] {
        draw(
            app,
            ctx,
            RawInput {
                events: vec![
                    Event::PointerMoved(at),
                    Event::PointerButton {
                        pos: at,
                        pressed,
                        button: PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            starts,
            label,
        );
    }
    true
}

#[test]
fn choosing_an_output_never_changes_the_default_and_lan_colors_need_fresh_approval() {
    let (mut app, ctx, script) = setup();
    let mut starts = vec![];
    let mut press =
        |app: &mut App, label: &str| assert!(click(app, &ctx, &mut starts, label), "{label}");
    press(&mut app, tr("Refresh outputs"));
    let (request, job, _) = script.next_request().unwrap();
    assert!(matches!(job, Job::Speakers(None)));
    script.deliver(Some(request), Reply::Speakers(false, Ok(list())));
    app.replies();
    press(&mut app, tr(BEGIN));
    assert!(!app.meter_active());
    press(&mut app, tr("Select device"));
    press(&mut app, "Speakers (2)");
    assert_eq!(app.game_lights.meter.key, Some([2; 32]));
    assert!(!app.game_lights.meter.network);
    press(&mut app, label(Mode::Desk));
    press(&mut app, tr(NETWORK));
    press(&mut app, tr(BEGIN));
    assert!(app.meter_active());
    assert_eq!(app.output_list().unwrap().as_ref().unwrap().active, [1; 32]);
    press(&mut app, tr(END));
    assert!(!app.meter_active() && !app.game_lights.meter.network);
    press(&mut app, tr(BEGIN));
    assert!(app.meter_active());
    assert_eq!(
        starts,
        [([2; 32], Mode::Desk, true), ([2; 32], Mode::Desk, false)]
    );
    assert!(script.next_request().is_none());
}

#[test]
fn every_language_can_start_see_signal_loss_and_stop_on_a_narrow_card() {
    let old = Language::current();
    let mut missing = Vec::new();
    for &language in Language::ALL {
        language.activate();
        for key in [
            CONSENT,
            VISIBLE,
            NETWORK,
            CALIBRATE,
            "Energy colors",
            "Possible impact",
            BEGIN,
            END,
            meter::SELECT,
            meter::QUIET,
            meter::PRIVATE,
        ] {
            if language != Language::English {
                assert_ne!(tr(key), key, "{language:?}");
            }
        }
        let context = trf!("Stopped lighting for {0}", "BlackWidow V4 Pro");
        for error in [
            meter::MISSING,
            meter::LOUD,
            meter::CALIBRATING,
            meter::STOPPED,
            meter::QUIET,
            meter::SELECT,
            meter::PRIVATE,
        ] {
            assert_eq!(
                notice(format!("Stopped lighting for BlackWidow V4 Pro: {error}")),
                format!("{context}: {}", tr(error))
            );
        }
        let (mut app, ctx, script) = setup();
        let mut starts = vec![];
        assert!(
            draw(
                &mut app,
                &ctx,
                RawInput::default(),
                &mut starts,
                tr("Refresh outputs")
            )
            .is_some()
        );
        assert!(starts.is_empty() && script.next_request().is_none());
        app.speakers_received(false, Ok(list()));
        app.game_lights.meter.choose(Some([2; 32]));
        for text in [
            tr(CONSENT),
            tr(VISIBLE),
            tr(NETWORK),
            label(Mode::Spectrum),
            label(Mode::Desk),
            label(Mode::Energy),
        ] {
            if draw(&mut app, &ctx, RawInput::default(), &mut starts, text).is_none() {
                missing.push((language, text));
            }
        }
        if !click(&mut app, &ctx, &mut starts, tr(BEGIN))
            || starts != [([2; 32], Mode::Peak, false)]
        {
            missing.push((language, tr(BEGIN)));
            continue;
        }
        let run = app.game_lights.meter.running.as_mut().unwrap();
        run.session = Session::simulated(live(Mode::Peak, false));
        if draw(
            &mut app,
            &ctx,
            RawInput::default(),
            &mut starts,
            tr(meter::QUIET),
        )
        .is_none()
        {
            missing.push((language, tr(meter::QUIET)));
        }
        if !click(&mut app, &ctx, &mut starts, tr(END)) || app.meter_active() {
            missing.push((language, tr(END)));
        }
        if !click(&mut app, &ctx, &mut starts, label(Mode::Energy))
            || draw(
                &mut app,
                &ctx,
                RawInput::default(),
                &mut starts,
                tr(CALIBRATE),
            )
            .is_none()
            || !click(&mut app, &ctx, &mut starts, tr(BEGIN))
            || starts.last() != Some(&([2; 32], Mode::Energy, false))
        {
            missing.push((language, label(Mode::Energy)));
            continue;
        }
        for (progress, loud, message) in [
            (40, false, tr(CALIBRATE)),
            (100, false, tr("Now play an Audio Meter effect.")),
            (100, true, tr(meter::LOUD)),
        ] {
            let entry = meter::Energy::simulated(progress, 45, loud, None);
            app.game_lights.meter.running.as_mut().unwrap().session =
                Session::simulated(Status::Live {
                    signal: Signal::analyzed(entry),
                    sounding: true,
                });
            if draw(&mut app, &ctx, RawInput::default(), &mut starts, message).is_none() {
                missing.push((language, message));
            }
        }
        if !click(&mut app, &ctx, &mut starts, tr(END)) || app.meter_active() {
            missing.push((language, tr(END)));
        }
        assert!(script.next_request().is_none());
    }
    old.activate();
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn a_stale_zero_or_ambiguous_output_cannot_start_a_monitor() {
    for key in [[0; 32], [2; 32], [3; 32]] {
        let (mut app, ctx, script) = setup();
        let mut starts = vec![];
        let mut list = list();
        list.available.push(Output {
            key: [2; 32],
            pid: None,
            blade: None,
            label: "Replacement".to_owned(),
        });
        app.speakers_received(false, Ok(list));
        app.game_lights.meter.choose(Some(key));
        app.game_lights.meter.network = true;
        assert!(click(&mut app, &ctx, &mut starts, tr(BEGIN)));
        assert!(starts.is_empty());
        assert!(app.game_lights.meter.key.is_none());
        assert!(!app.game_lights.meter.network);
        assert!(script.next_request().is_none());
    }
}

#[test]
fn page_changes_preserve_visible_playback_but_hide_exit_and_management_loss_revoke_it() {
    for stop in 0..6 {
        let (mut app, ctx, script) = setup();
        app.speakers_received(false, Ok(list()));
        app.game_lights.meter.choose(Some([2; 32]));
        app.game_lights.meter.network = true;
        let mut starts = vec![];
        assert!(click(&mut app, &ctx, &mut starts, tr(BEGIN)));
        assert!(app.meter_active());
        app.page = Screen::GamerRoom;
        let mut input = RawInput {
            focused: false,
            ..Default::default()
        };
        let _ = ctx.run_logic(&input, |ctx| app.poll_meter(ctx));
        assert!(app.meter_active());
        match stop {
            0 => {
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .minimized = Some(true)
            }
            1 => app.closing = true,
            2 => app.exit_after_io = true,
            3 => app.hardware.lighting_disabled = true,
            4 => app.devices.lighting_request = Some((LightingPreference::Management, false)),
            _ => {
                app.tray = Some(crate::tray::Tray::mock(&ctx, true, false));
                app.close_window(&ctx);
            }
        }
        let _ = ctx.run_logic(&input, |ctx| app.poll_meter(ctx));
        assert!(!app.meter_active() && !app.game_lights.meter.network);
        assert_eq!(app.game_lights.meter.ended, Some(meter::STOPPED));
        assert!(script.next_request().is_none());
    }
}

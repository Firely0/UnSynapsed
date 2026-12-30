//! A synthetic meter, scoped arrivals, and a scripted worker. No contact
//! with physical seats, applications, audio devices or the real desktop.
use super::*;
use crate::{catalog::freyja::PID, meter::Energy, worker::script::Script};

fn seat() -> Unit {
    Unit::new(PID, b"selected-seat", 1)
}

fn live() -> Status {
    Status::Live {
        signal: Signal::analyzed(Energy::simulated(100, 63, false, None)),
        sounding: true,
    }
}

fn setup() -> (App, Context, Script) {
    let (mut app, ctx, script) = super::super::tests::setup();
    app.page = Screen::Product;
    app.hardware.inventory_current = true;
    app.hardware.selected = Some(PID);
    app.hardware.connected.push(PID);
    app.hardware.arrivals.insert(PID, seat());
    app.hardware.units.push(seat());
    app.hardware.received(
        PID,
        Ok(vec![
            (
                Control::Haptics,
                Ok(Value::Haptics {
                    enabled: true,
                    level: 2,
                }),
            ),
            (Control::HapticZone(Zone::UpperBack), Ok(Value::Monitor(32))),
            (Control::HapticZone(Zone::LowerBack), Ok(Value::Monitor(0))),
            (Control::HapticZone(Zone::LeftLeg), Ok(Value::Monitor(51))),
            (
                Control::HapticZone(Zone::RightLeg),
                Err("Unavailable".into()),
            ),
        ]),
    );
    app.game_lights.meter.mode = Mode::Energy;
    app.game_lights.meter.running = Some(calibrated_run());
    (app, ctx, script)
}

fn calibrated_run() -> Run {
    Run {
        label: "Speakers (2)".into(),
        session: Session::simulated(live()),
        status: live(),
        zone: None,
    }
}

fn draw(app: &mut App, ctx: &Context, input: RawInput) -> Vec<(String, Pos2)> {
    let frame = crate::ui::offscreen_frame(
        ctx,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(266., 1700.))),
            ..input
        },
        |ui| {
            // Loading a new font atlas can outlast the 160 ms signal window.
            // Sample on this frame, as a running meter would.
            if let Some(run) = &app.game_lights.meter.running {
                run.session.advance(live());
            }
            app.poll_meter(ctx);
            if let Some(target) = app.freyja.impact_active() {
                app.live_impacts(ui, target);
            } else {
                app.impact_options(ui, seat(), true);
            }
        },
    );
    frame
        .shapes
        .iter()
        .filter_map(|s| {
            let Shape::Text(t) = &s.shape else {
                return None;
            };
            assert!(
                !t.galley.elided
                    && s.clip_rect
                        .expand(1.)
                        .contains_rect(t.visual_bounding_rect()),
                "{:?} {} {:?} {:?}",
                Language::current(),
                t.galley.text(),
                t.visual_bounding_rect(),
                s.clip_rect
            );
            Some((
                t.galley.text().to_owned(),
                t.visual_bounding_rect().center(),
            ))
        })
        .collect()
}

fn press(app: &mut App, ctx: &Context, key: &str) {
    draw(app, ctx, RawInput::default());
    let labels = draw(app, ctx, RawInput::default());
    let (_, at) = labels
        .iter()
        .find(|(text, _)| text == tr(key))
        .unwrap_or_else(|| panic!("{key} {labels:?}"));
    for pressed in [true, false] {
        draw(
            app,
            ctx,
            RawInput {
                events: vec![
                    Event::PointerMoved(*at),
                    Event::PointerButton {
                        pos: *at,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
        );
    }
}

#[test]
fn calibrated_energy_does_not_start_pulses_until_a_verified_zone_is_explicitly_selected() {
    let (mut app, ctx, script) = setup();
    for key in ["Lower back", "Left leg", "Right leg", START] {
        press(&mut app, &ctx, key);
        assert!(
            app.game_lights
                .meter
                .running
                .as_ref()
                .unwrap()
                .zone
                .is_none()
        );
        assert!(!app.freyja.active() && script.next_request().is_none());
    }
    press(&mut app, &ctx, "Upper back");
    press(&mut app, &ctx, START);
    let (id, Job::Freyja(request), arrival) = script.next_request().unwrap() else {
        panic!()
    };
    assert_eq!(arrival, Some(seat()));
    assert_eq!(request.pid, PID);
    assert_eq!(
        app.freyja.impact_active(),
        app.hardware.impact_target(seat(), Zone::UpperBack)
    );
    script.deliver(Some(id), Reply::Freyja(Ok(IMPACT_ENABLED)));
    app.replies();
    assert_eq!(app.hardware.message, IMPACT_ENABLED);
    press(&mut app, &ctx, STOP);
    assert!(!app.freyja.active() && app.meter_active());
    assert!(script.next_request().is_none());
    drop(request);
}

#[test]
fn stale_control_receipts_unread_drafts_and_a_changed_arrival_cannot_grant_a_pulse() {
    for case in 0..7 {
        let (mut app, ctx, script) = setup();
        press(&mut app, &ctx, "Upper back");
        assert!(
            app.game_lights
                .meter
                .running
                .as_ref()
                .unwrap()
                .zone
                .is_some()
        );
        let h = &mut app.hardware;
        match case {
            0 => h.readings[1].2 = Some(Value::Monitor(33)),
            1 => h.readings[0].1 = Err("Unknown".into()),
            2 => h.readings.push(h.readings[1].clone()),
            3 => {
                h.arrivals.insert(PID, Unit::new(PID, b"selected-seat", 2));
            }
            4 => h.inventory_current = false,
            5 => h.connected.push(PID),
            _ => {
                h.readings[1].1 = Ok(Value::Monitor(33));
                h.readings[1].2 = Some(Value::Monitor(33));
            }
        }
        press(&mut app, &ctx, START);
        assert!(!app.freyja.active() && script.next_request().is_none());
        assert!(
            app.game_lights
                .meter
                .running
                .as_ref()
                .unwrap()
                .zone
                .is_none()
        );
    }
}

#[test]
fn stopping_before_a_receipt_or_losing_the_output_seat_or_approval_revokes_the_request() {
    for case in 0..5 {
        let (mut app, ctx, script) = setup();
        press(&mut app, &ctx, "Upper back");
        press(&mut app, &ctx, START);
        let (id, Job::Freyja(request), _) = script.next_request().unwrap() else {
            panic!()
        };
        assert!(app.freyja.active());
        let run = app.game_lights.meter.running.as_ref().unwrap();
        match case {
            0 => app.stop_meter(),
            1 => run.session.advance(Status::Ended(meter::MISSING)),
            2 => run.session.advance(Status::Live {
                signal: Signal::analyzed(Energy::simulated(100, 80, true, None)),
                sounding: true,
            }),
            3 => app.hardware.inventory_current = false,
            _ => {
                app.hardware
                    .arrivals
                    .insert(PID, Unit::new(PID, b"selected-seat", 2));
            }
        }
        let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_meter(ctx));
        assert!(!app.freyja.active());
        script.deliver(Some(id), Reply::Freyja(Ok(IMPACT_ENABLED)));
        app.replies();
        assert_ne!(app.hardware.message, IMPACT_ENABLED);
        assert_eq!(app.meter_active(), case >= 2);
        drop(request);
    }
}

#[test]
fn the_decision_and_stop_are_readable_on_a_narrow_panel_in_all_languages() {
    let old = Language::current();
    for &language in Language::ALL {
        language.activate();
        let (mut app, ctx, script) = setup();
        ctx.set_pixels_per_point(1.5);
        crate::ui::configure_fonts(&ctx);
        for key in [
            FIRST,
            WARNING,
            LIMITS,
            START,
            STOP,
            IMPACT_ENABLED,
            "Impact pulses",
            "Stop other seat haptics first.",
            "Haptic intensity changed. Read the levels again.",
        ] {
            if language != Language::English {
                assert_ne!(tr(key), key, "{language:?}");
            }
        }
        // Populate this language's font atlas before starting the timed
        // sample. Cold glyph layout can outlast the 160 ms impact window.
        draw(&mut app, &ctx, RawInput::default());
        app.game_lights.meter.running = Some(calibrated_run());
        let text = draw(&mut app, &ctx, RawInput::default());
        for label in [tr(WARNING), tr(LIMITS), tr(START), "Speakers (2)"] {
            assert!(
                text.iter().any(|(s, _)| s == label),
                "{language:?} {label} {text:?}"
            );
        }
        assert!(!app.freyja.active() && script.next_request().is_none());
        let target = app.hardware.impact_target(seat(), Zone::UpperBack).unwrap();
        let run = app.game_lights.meter.running.as_ref().unwrap();
        run.session.advance(live());
        let request = app.freyja.impact_request(&run.session, target).unwrap();
        let active = draw(&mut app, &ctx, RawInput::default());
        assert!(active.iter().any(|(s, _)| s == tr(STOP)));
        drop(request);
        app.stop_meter();
        let inactive = draw(&mut app, &ctx, RawInput::default());
        assert!(inactive.iter().any(|(s, _)| s == tr(FIRST)));
        assert!(!app.freyja.active() && script.next_request().is_none());
    }
    old.activate();
}

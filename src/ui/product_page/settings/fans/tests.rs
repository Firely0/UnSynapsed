//! Exercise real pointer gestures with a scripted worker. Library writes
//! are blocked unless the test provides a temporary profile directory.
use super::*;

const FIXED: Reading = Reading::Pad {
    software: true,
    mode: 1,
    step: 44,
};
const OFF: Reading = Reading::Pad {
    software: false,
    mode: 6,
    step: 0,
};
const DUAL: Reading = Reading::PadTargets {
    firmware: [0, 32],
    software: [1, 44],
};

struct Pad {
    ctx: Context,
    app: Box<App>,
    form: Form,
    sent: Vec<Job>,
}

impl Pad {
    fn new(actual: Reading) -> Self {
        let ctx = Context::default();
        let mut app = Box::new(App::scripted(&ctx).0);
        app.load_error = Some("No library access in offscreen tests".into());
        app.hardware.connected.push(PAD);
        app.hardware.selected = Some(PAD);
        app.hardware
            .received(PAD, Ok(vec![(Control::Vent(1), Ok(Value::Vent(actual)))]));
        Self {
            ctx,
            app,
            form: Form::default(),
            sent: Vec::new(),
        }
    }
    // Preload just the expected result in memory. An unexpected edit would
    // need a real save, which the load error above rejects before any I/O.
    fn expect_local(&mut self, program: &Program, rpm: bool) {
        let p = &crate::catalog::PRODUCTS[&PAD];
        let set = self.app.library.products.entry(p.model).or_default();
        let plans = Plans {
            channels: BTreeMap::from([(1, program.clone())]),
            show_rpm: rpm,
            ..Default::default()
        };
        set.preferences.insert(
            set.selected.clone(),
            Preferences::from([(vent::key(PAD), Preference::Fans(Box::new(plans)))]),
        );
    }
    fn draw(&mut self, events: Vec<Event>) -> FullOutput {
        let p = &crate::catalog::PRODUCTS[&PAD];
        crate::ui::offscreen_frame(
            &self.ctx,
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(760.);
                if let Some(job) = self.app.fan_editor(ui, p, &mut self.form) {
                    self.sent.push(job);
                }
            },
        )
    }
    fn at(&mut self, label: &str) -> Pos2 {
        let out = self.draw(vec![]);
        out.shapes
            .iter()
            .rev()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() * 0.5),
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {label}"))
    }
    // Read the preview from the visible preset on the next held frame.
    // A drag must not appear as a local edit that can be saved separately.
    fn preview(&mut self) -> Program {
        let frame = self.draw(vec![]);
        let mut preview = FIXED.initial(PAD);
        preview.levels[1] = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) => t
                    .galley
                    .text()
                    .strip_prefix("Medium\n")?
                    .strip_suffix(" RPM")?
                    .parse()
                    .ok(),
                _ => None,
            })
            .expect("medium speed preview");
        assert!(
            self.form.draft.is_empty() && self.sent.is_empty() && self.app.confirmation.is_none()
        );
        preview
    }
    fn button(&mut self, pos: Pos2, pressed: bool) {
        self.draw(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    fn click(&mut self, label: &str) {
        let at = self.at(label);
        self.button(at, true);
        assert!(self.sent.is_empty() && self.app.confirmation.is_none());
        self.button(at, false);
        assert!(
            self.app.desk.message.is_none(),
            "{:?}",
            self.app.desk.message
        );
    }
    fn focus_speed(&mut self, rpm: bool) {
        self.click(if rpm { "2200" } else { "81" });
        self.draw(vec![]);
        assert!(self.ctx.text_edit_focused());
    }
    fn direct(&mut self, actual: Reading, desired: &Program) {
        assert!(self.app.confirmation.is_none() && self.form.draft.is_empty());
        let [Job::Fans(job)] = self.sent.as_slice() else {
            panic!("expected exactly one direct command")
        };
        let (plans, live) = job.start.as_ref().unwrap();
        assert_eq!(job.pid, PAD);
        assert_eq!(plans.channels[&1], *desired);
        assert_eq!(live[&1], actual);
    }
}

#[test]
fn tabbing_out_of_a_fan_name_saves_only_the_label() {
    use crate::ui::test_input::{button, frame, key, label};
    for (modifiers, interruption) in [
        (Modifiers::NONE, None),
        (Modifiers::SHIFT, None),
        (Modifiers::SHIFT, Some(key(Key::Escape))),
        (Modifiers::SHIFT, Some(Event::WindowFocused(false))),
    ] {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let ctx = Context::default();
            let (mut app, script) = App::scripted(&ctx);
            app.test_desktop(&dir);
            let p = &crate::catalog::PRODUCTS[&PWM];
            let mut form = Form::default();
            let mut plans = Plans {
                names: BTreeMap::from([(1, "Left".into())]),
                selected: Some(1),
                ..Default::default()
            };
            form.saved
                .insert(vent::key(PWM), Preference::Fans(Box::new(plans.clone())));
            let revision = app.saves.revision();
            let mut draw = |events| frame(&ctx, 620., events, |ui| app.fan_card(ui, p, &mut form));
            let at = label(&draw(vec![]), "Left");
            draw(vec![
                Event::PointerMoved(at),
                button(at, PointerButton::Primary, true),
            ]);
            draw(vec![button(at, PointerButton::Primary, false)]);
            assert!(ctx.text_edit_focused());
            draw(vec![key(Key::End), Event::Text(" rear".into())]);
            draw(vec![Event::Key {
                key: Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]);
            let commit = interruption.is_none();
            draw(interruption.into_iter().collect());
            draw(vec![]);
            if commit {
                plans.names.insert(1, "Left rear".into());
            }
            assert_eq!(
                form.saved[&vent::key(PWM)],
                Preference::Fans(Box::new(plans)),
                "{modifiers:?}"
            );
            assert_eq!(app.saves.revision(), revision + u64::from(commit));
            assert!(form.draft.is_empty() && app.confirmation.is_none());
            assert!(script.next_request().is_none());
        });
    }
}

#[test]
fn filling_an_unset_pad_speed_does_not_apply_it_or_other_missing_presets() {
    let mut pad = Pad::new(OFF);
    let mut desired = Program::default_for(PAD);
    desired.levels = [1350, 0, 0];
    desired.unset = [false, true, true];
    let mut saved = Plans::default();
    saved.channels.insert(1, desired.clone());
    pad.form
        .saved
        .insert(vent::key(PAD), Preference::Fans(Box::new(saved)));
    desired.unset[1] = false;
    desired.levels[1] = 2200;
    pad.expect_local(&desired, false);
    pad.at("Medium\n—");
    pad.click("Use default · 2200 RPM");
    pad.draw(vec![]);
    pad.at("Medium\n2200 RPM");
    pad.at("High\n—");
    assert!(pad.sent.is_empty() && pad.app.confirmation.is_none());
    assert!(pad.form.draft.is_empty());
}

#[test]
fn preset_off_step_and_reset_each_send_one_checked_command() {
    let changed = Reading::Pad {
        software: true,
        mode: 1,
        step: 36,
    };
    for (actual, label, mode, fixed, speed) in [
        (FIXED, "Low\n1600 RPM", Mode::Fixed, 0, 1600),
        (DUAL, "High\n2700 RPM", Mode::Fixed, 2, 2700),
        (DUAL, "Medium\n2200 RPM", Mode::Fixed, 1, 2200),
        (FIXED, "Fan off", Mode::Off, 1, 2200),
        (OFF, "Fan off", Mode::Off, 1, 2200),
        (FIXED, "On device", Mode::Auto, 1, 2200),
        (FIXED, "+", Mode::Fixed, 1, 2250),
        (FIXED, "−", Mode::Fixed, 1, 2150),
        (changed, "Reset speed", Mode::Fixed, 1, 2200),
    ] {
        let mut pad = Pad::new(actual);
        let mut desired = actual.initial(PAD);
        desired.mode = mode;
        desired.fixed = fixed;
        desired.levels[fixed as usize] = speed;
        pad.expect_local(&desired, false);
        let at = pad.at(label);
        pad.button(at, true);
        pad.draw(vec![
            Event::WindowFocused(false),
            Event::WindowFocused(true),
        ]);
        pad.button(at, false);
        assert!(pad.sent.is_empty() && pad.form.draft.is_empty(), "{label}");
        pad.click(label);
        pad.direct(actual, &desired);
    }
}

#[test]
fn a_cancelled_pad_speed_cannot_be_applied_by_the_next_step() {
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let mut pad = Pad::new(FIXED);
        pad.app.test_desktop(&dir);
        pad.app.load_error = None;
        let at = pad.at("−") + vec2(115., 0.);
        let moved = at + vec2(80., 0.);
        pad.button(at, true);
        pad.draw(vec![Event::PointerMoved(moved)]);
        pad.draw(vec![crate::ui::test_input::key(Key::Escape)]);
        pad.button(moved, false);
        assert!(pad.sent.is_empty() && pad.app.confirmation.is_none());
        let mut desired = FIXED.initial(PAD);
        desired.levels[1] += 50;
        pad.click("+");
        pad.direct(FIXED, &desired);
    });
}

#[test]
fn a_disabled_pad_slider_cannot_save_an_interrupted_drag() {
    let mut pad = Pad::new(FIXED);
    let at = pad.at("−") + vec2(115., 0.);
    let moved = at + vec2(80., 0.);
    pad.button(at, true);
    pad.draw(vec![Event::PointerMoved(moved)]);
    assert_ne!(pad.preview(), FIXED.initial(PAD));
    pad.app.stopped = true;
    pad.button(moved, false);
    assert!(pad.sent.is_empty() && pad.form.draft.is_empty() && pad.app.desk.message.is_none());
}

#[test]
fn focused_pad_speed_cannot_be_reinterpreted_when_the_units_change() {
    for (rpm, draft) in [(false, None), (false, Some("50")), (true, Some("75"))] {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let mut pad = Pad::new(FIXED);
            pad.app.test_desktop(&dir);
            pad.app.load_error = None;
            let mut plans = Plans {
                channels: BTreeMap::from([(1, FIXED.initial(PAD))]),
                show_rpm: rpm,
                ..Default::default()
            };
            let key = vent::key(PAD);
            pad.form
                .saved
                .insert(key.clone(), Preference::Fans(Box::new(plans.clone())));
            pad.focus_speed(rpm);
            if let Some(text) = draft {
                pad.draw(vec![Event::Text(text.into())]);
            }
            pad.click(if rpm { "%" } else { "RPM" });
            pad.draw(vec![]);
            plans.show_rpm = !rpm;
            assert!(pad.sent.is_empty() && pad.app.confirmation.is_none());
            assert_eq!(pad.form.saved[&key], Preference::Fans(Box::new(plans)));
            assert!(pad.form.draft.is_empty());
            pad.focus_speed(!rpm);
            pad.draw(vec![Event::Text(if rpm { "50" } else { "1350" }.into())]);
            pad.draw(vec![crate::ui::test_input::key(Key::Enter)]);
            let mut desired = FIXED.initial(PAD);
            desired.levels[1] = 1350;
            pad.direct(FIXED, &desired);
        });
    }
}

#[test]
fn focused_pad_speed_cannot_follow_an_equal_speed_on_another_preset() {
    for rpm in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let mut pad = Pad::new(FIXED);
            pad.app.test_desktop(&dir);
            pad.app.load_error = None;
            let mut desired = FIXED.initial(PAD);
            desired.levels[0] = desired.levels[1];
            let plans = Plans {
                channels: BTreeMap::from([(1, desired.clone())]),
                show_rpm: rpm,
                ..Default::default()
            };
            pad.form
                .saved
                .insert(vent::key(PAD), Preference::Fans(Box::new(plans)));
            pad.focus_speed(rpm);
            pad.draw(vec![Event::Text(if rpm { "1350" } else { "50" }.into())]);
            desired.fixed = 0;
            pad.click("Low\n2200 RPM");
            pad.draw(vec![]);
            pad.direct(FIXED, &desired);
        });
    }
}

#[test]
fn changing_units_is_local_and_a_drag_waits_for_release_in_both_views() {
    for rpm in [false, true] {
        let mut pad = Pad::new(FIXED);
        if rpm {
            pad.expect_local(&FIXED.initial(PAD), true);
            pad.click("RPM");
            assert!(pad.sent.is_empty() && pad.app.confirmation.is_none());
        }
        let pos = pad.at("−") + vec2(120., 0.);
        pad.button(pos, true);
        let moved = pos + vec2(100., 0.);
        pad.draw(vec![Event::PointerMoved(moved)]);
        let desired = pad.preview();
        assert_ne!(desired.levels[1], 2200);
        assert_eq!(desired.levels[1] % 50, 0);
        pad.expect_local(&desired, rpm);
        pad.button(moved, false);
        pad.draw(vec![]);
        pad.direct(FIXED, &desired);
    }
}

#[test]
fn first_unknown_change_and_curves_still_need_review() {
    let unknown = Reading::PadUnknown([9, 9, 0]);
    let mut pad = Pad::new(unknown);
    let mut desired = unknown.initial(PAD);
    desired.mode = Mode::Off;
    pad.expect_local(&desired, false);
    pad.click("Fan off");
    assert!(pad.sent.is_empty());
    let Some(Job::Fans(job)) = pad.app.confirmation.as_ref() else {
        panic!("expected review")
    };
    assert_eq!(job.start.as_ref().unwrap().1[&1], unknown);

    let mut pad = Pad::new(FIXED);
    let mut curve = FIXED.initial(PAD);
    curve.mode = Mode::Curve;
    pad.expect_local(&curve, false);
    pad.click("Smart Fan Curve");
    assert!(pad.sent.is_empty() && pad.app.confirmation.is_none());
    pad.click("Review fan settings");
    assert!(pad.sent.is_empty() && matches!(pad.app.confirmation, Some(Job::Fans(_))));

    for reading in [unknown, DUAL] {
        let mut locked = Pad::new(reading);
        locked.click("Smart Fan Curve");
        assert!(locked.sent.is_empty() && locked.app.confirmation.is_none());
        assert!(locked.form.draft.is_empty());
    }
}

#[test]
fn opening_pad_settings_never_sends_a_saved_speed_or_skips_curve_review() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    let p = &crate::catalog::PRODUCTS[&PAD];
    app.hardware.connected.push(PAD);
    app.hardware.selected = Some(PAD);
    let off = Reading::Pad {
        software: false,
        mode: 6,
        step: 0,
    };
    for (actual, mode, quick) in [
        (off, Mode::Fixed, true),
        (off, Mode::Curve, false),
        (Reading::PadUnknown([9, 9, 0]), Mode::Fixed, false),
    ] {
        app.hardware
            .received(PAD, Ok(vec![(Control::Vent(1), Ok(Value::Vent(actual)))]));
        let mut program = Program::default_for(PAD);
        program.mode = mode;
        let plans = Plans {
            channels: BTreeMap::from([(1, program)]),
            ..Default::default()
        };
        let mut form = Form {
            saved: Preferences::from([(vent::key(PAD), Preference::Fans(Box::new(plans)))]),
            ..Default::default()
        };
        let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(430.);
            app.fan_card(ui, p, &mut form);
        });
        let review = output.shapes.iter().any(
            |s| matches!(&s.shape, Shape::Text(t) if t.galley.text()==tr("Review fan settings")),
        );
        assert_eq!(review, !quick, "{actual:?} {mode:?}");
        assert!(app.pending.is_none() && app.confirmation.is_none());
        assert!(form.draft.is_empty());
    }
}

#[test]
fn firmware_presets_and_the_software_selector_use_the_current_readback() {
    let automatic = Reading::Pad {
        software: false,
        mode: 4,
        step: 0,
    };
    let mut pad = Pad::new(automatic);
    let mut desired = automatic.initial(PAD);
    desired.index = 2;
    pad.expect_local(&desired, false);
    pad.click("Performance");
    pad.direct(automatic, &desired);

    // Matching one of two selectors does not establish which one is in use.
    // An explicit click must be able to reassert that preset.
    let mut pad = Pad::new(DUAL);
    let desired = DUAL.initial(PAD);
    pad.click("Medium\n2200 RPM");
    pad.direct(DUAL, &desired);
}

#[test]
fn a_cancelled_fan_touch_cannot_be_finished_by_tapping_elsewhere() {
    use crate::ui::test_input::{button, touch};
    let mut pad = Pad::new(OFF);
    let at = pad.at("Fan off");
    let outside = at + vec2(0., 100.);
    for pos in [at, outside] {
        pad.draw(vec![
            touch(TouchPhase::Start, pos),
            Event::PointerMoved(pos),
            button(pos, PointerButton::Primary, true),
        ]);
        if pos == at {
            pad.draw(vec![touch(TouchPhase::Cancel, pos), Event::PointerGone]);
        } else {
            pad.draw(vec![
                touch(TouchPhase::End, pos),
                button(pos, PointerButton::Primary, false),
                Event::PointerGone,
            ]);
        }
    }
    assert!(pad.sent.is_empty() && pad.form.draft.is_empty());
    pad.click("Fan off");
    pad.direct(OFF, &OFF.initial(PAD));
}

#[test]
fn moving_after_a_pad_refresh_requires_the_same_live_setting() {
    let changed = Reading::Pad {
        software: true,
        mode: 1,
        step: 46,
    };
    for refresh in [Some(FIXED), Some(changed), Some(DUAL), None] {
        let mut pad = Pad::new(FIXED);
        let pos = pad.at("−") + vec2(115., 0.);
        pad.button(pos, true);
        pad.draw(vec![Event::PointerMoved(pos + vec2(80., 0.))]);
        let held = pad.preview();
        assert_ne!(held, FIXED.initial(PAD));
        pad.app.hardware.received(
            PAD,
            Ok(vec![(
                Control::Vent(1),
                refresh.map(Value::Vent).ok_or_else(|| "timeout".into()),
            )]),
        );
        let moved = pos + vec2(195., 0.);
        pad.draw(vec![Event::PointerMoved(moved)]);
        if refresh == Some(FIXED) {
            let desired = pad.preview();
            assert_ne!(desired, held);
            pad.expect_local(&desired, false);
            pad.button(moved, false);
            pad.direct(FIXED, &desired);
        } else {
            pad.button(moved, false);
            assert!(pad.sent.is_empty() && pad.app.confirmation.is_none());
            assert!(pad.form.draft.is_empty() && pad.app.desk.message.is_none());
        }
    }
}

#[test]
fn a_pad_slider_cannot_resume_after_its_reading_disappears_and_returns() {
    let mut pad = Pad::new(FIXED);
    let pos = pad.at("−") + vec2(115., 0.);
    pad.button(pos, true);
    pad.draw(vec![Event::PointerMoved(pos + vec2(80., 0.))]);
    assert_ne!(pad.preview(), FIXED.initial(PAD));
    pad.app.hardware.received(PAD, Err("timeout".into()));
    pad.draw(vec![]);
    pad.app
        .hardware
        .received(PAD, Ok(vec![(Control::Vent(1), Ok(Value::Vent(FIXED)))]));
    let moved = pos + vec2(195., 0.);
    pad.draw(vec![Event::PointerMoved(moved)]);
    assert_eq!(pad.preview(), FIXED.initial(PAD));
    pad.button(moved, false);
    assert!(
        pad.sent.is_empty() && pad.app.confirmation.is_none(),
        "unexpected jobs: {}",
        pad.sent.len()
    );
    assert!(pad.form.draft.is_empty() && pad.app.desk.message.is_none());
}

#[test]
fn stale_drag_and_failed_reads_cannot_send_a_speed() {
    for refresh in [Some(DUAL), None] {
        let mut pad = Pad::new(FIXED);
        let pos = pad.at("−") + vec2(115., 0.);
        pad.button(pos, true);
        pad.draw(vec![Event::PointerMoved(pos + vec2(80., 0.))]);
        assert_ne!(pad.preview(), FIXED.initial(PAD));
        pad.app.hardware.received(
            PAD,
            Ok(vec![(
                Control::Vent(1),
                refresh.map(Value::Vent).ok_or_else(|| "timeout".into()),
            )]),
        );
        pad.button(pos + vec2(120., 0.), false);
        pad.draw(vec![]);
        assert!(pad.sent.is_empty() && pad.app.confirmation.is_none());
    }
    let mut pad = Pad::new(FIXED);
    pad.app.hardware.received(PAD, Err("timeout".into()));
    let mut desired = FIXED.initial(PAD);
    desired.mode = Mode::Off;
    pad.expect_local(&desired, false);
    pad.click("Fan off");
    assert!(pad.sent.is_empty() && pad.app.confirmation.is_none());
    pad.click("Refresh");
    assert!(matches!(pad.sent.as_slice(), [Job::Inspect(PAD)]));
}

#[test]
fn active_session_reports_its_own_target_and_only_stop_sends() {
    let mut pad = Pad::new(FIXED);
    let actual = Reading::Pad {
        software: true,
        mode: 1,
        step: 41,
    };
    let mut curve = FIXED.initial(PAD);
    curve.mode = Mode::Curve;
    let expected_source = format!("Source · {}", curve.source.name());
    pad.app.hardware.fan_sessions.insert(
        PAD,
        vent::session::Status {
            profile: "Default".into(),
            active: Plans {
                channels: BTreeMap::from([(1, curve)]),
                ..Default::default()
            },
            reported: BTreeMap::from([(1, actual)]),
            temperature: Some(523),
        },
    );
    // The gauge must use the last session target, not the old manual one.
    pad.at("2050");
    pad.click("°F");
    pad.at("Temperature   126.1 °F");
    pad.at(&expected_source);
    assert!(pad.sent.is_empty() && pad.app.confirmation.is_none());
    pad.click("Refresh");
    assert!(pad.sent.is_empty() && pad.app.confirmation.is_none());
    let mut desired = FIXED.initial(PAD);
    desired.mode = Mode::Off;
    pad.expect_local(&desired, false);
    pad.click("Fan off");
    assert!(pad.sent.is_empty() && pad.app.confirmation.is_none());
    pad.click("Stop fan session");
    let [Job::Fans(job)] = pad.sent.as_slice() else {
        panic!("expected stop")
    };
    assert!(job.start.is_none());
}

#[test]
fn one_temperature_unit_covers_history_and_curve_without_editing_the_program() {
    let mut pad = Pad::new(FIXED);
    let mut curve = FIXED.initial(PAD);
    curve.mode = Mode::Curve;
    pad.expect_local(&curve, false);
    pad.click("Smart Fan Curve");
    pad.at("125°");
    pad.at("110°C");
    pad.click("°F");
    pad.at("257°");
    pad.at("230°F");
    pad.click("°C");
    pad.at("125°");
    pad.at("110°C");
    assert!(pad.form.draft.is_empty() && pad.sent.is_empty() && pad.app.confirmation.is_none());
}

#[test]
fn all_cooling_pages_share_the_display_unit_without_starting_a_control_session() {
    use crate::catalog::hanbo;
    let mut pad = Pad::new(FIXED);
    pad.click("°F");
    for pid in [CORE, PWM, hanbo::PID] {
        let out = crate::ui::offscreen_frame(&pad.ctx, RawInput::default(), |ui| {
            ui.set_width(460.);
            assert!(pad.app.system_temperatures(ui, pid));
            if pid == hanbo::PID {
                let mut curve = hanbo::Setting::new(hanbo::Part::Pump, hanbo::Mode::Advanced);
                let old = curve;
                crate::ui::cooler::modes(ui, hanbo::Part::Pump, &mut curve);
                assert_eq!(curve, old);
            }
        });
        let labels = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(labels.contains(&"257°"), "{labels:?}");
        match pid {
            CORE => assert!(labels.iter().any(|s| s.contains("outside this enclosure"))),
            hanbo::PID => assert!(labels.contains(&"68°") && labels.contains(&"140°")),
            _ => {}
        }
    }
    assert!(pad.form.draft.is_empty() && pad.sent.is_empty() && pad.app.confirmation.is_none());
}

#[test]
fn off_is_a_reported_preset_and_does_not_claim_a_speed() {
    let out = Pad::new(OFF).draw(vec![]);
    let labels = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) => Some(t.galley.text()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(labels.iter().filter(|v| **v == "Off preset").count(), 1);
    assert!(!labels.contains(&"Target unavailable"));
    assert!(!labels.contains(&"0 RPM"));
}

#[test]
fn hidden_windows_do_not_request_dashboard_samples() {
    for (focused, minimized, occluded, expected) in [
        (false, None, None, false),
        (true, None, None, true),
        (true, Some(true), None, false),
        (true, None, Some(true), false),
        (false, Some(false), Some(false), true),
    ] {
        let ctx = Context::default();
        let mut input = RawInput {
            focused,
            ..Default::default()
        };
        let viewport = input.viewports.get_mut(&ViewportId::ROOT).unwrap();
        viewport.minimized = minimized;
        viewport.occluded = occluded;
        crate::ui::offscreen_frame(&ctx, input, |ui| {
            assert_eq!(visible_for_sampling(ui), expected);
        });
    }
}

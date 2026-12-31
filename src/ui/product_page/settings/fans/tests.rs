//! Exercise real pointer gestures without dispatching a worker job or
//! allowing the local library to open any files.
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
        let mut app = Box::new(App::workspace(&ctx));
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
        pad.click(label);
        pad.direct(actual, &desired);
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
        let Some(Preference::Fans(plans)) = pad.form.draft.get(&vent::key(PAD)) else {
            panic!("drag did not edit speed")
        };
        let desired = plans.channels[&1].clone();
        assert_ne!(desired.levels[1], 2200);
        assert_eq!(desired.levels[1] % 50, 0);
        assert_eq!(plans.show_rpm, rpm);
        assert!(pad.sent.is_empty() && pad.app.confirmation.is_none());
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
fn stale_drag_and_failed_reads_cannot_send_a_speed() {
    for refresh in [Some(DUAL), None] {
        let mut pad = Pad::new(FIXED);
        let pos = pad.at("−") + vec2(115., 0.);
        pad.button(pos, true);
        pad.draw(vec![Event::PointerMoved(pos + vec2(80., 0.))]);
        assert!(!pad.form.draft.is_empty());
        assert!(pad.sent.is_empty() && pad.app.confirmation.is_none());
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

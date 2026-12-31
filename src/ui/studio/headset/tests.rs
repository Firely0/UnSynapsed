//! Headless UI and simulated GATT. No device enumeration or desktop input.
use super::*;
use crate::{
    catalog::ble::headset_lighting::Monitor,
    studio::{Kind, Layer, layout::Selection},
    ui::offscreen_frame,
};

const PID: u16 = 0x0530;

fn saved(pid: u16) -> Timeline {
    let mut layer = Layer::new(Kind::Static, 4000);
    layer.target = Some(Output::Product(pid));
    layer.pixels = Some(Selection {
        layout: 0,
        cells: [0, 1].into(),
    });
    Timeline {
        layers: vec![layer],
        ..Default::default()
    }
}

fn header() -> Chooser {
    Chooser {
        unit: Some(Monitor::paired(PID)),
        selected: Some("Save".into()),
        ..Default::default()
    }
}

fn render(
    ctx: &Context,
    chooser: &mut Chooser,
    events: Vec<Event>,
) -> (Vec<(String, Rect)>, Option<Action>) {
    let timelines = [("Save".to_owned(), saved(PID))].into();
    let mut action = None;
    let frame = offscreen_frame(
        ctx,
        RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(300., 1700.))),
            ..Default::default()
        },
        |ui| {
            ui.set_width(244.);
            ui.label(tr(TITLE));
            caption(ui, tr(CHOOSE));
            if let Some(next) = chooser.draw(ui, Monitor::paired(PID), 7, &timelines, true) {
                assert!(action.is_none());
                action = Some(next);
            }
        },
    );
    let labels = frame
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) => Some((
                t.galley.text().to_owned(),
                Rect::from_min_size(t.pos, t.galley.size()),
            )),
            _ => None,
        })
        .collect();
    (labels, action)
}

fn click(ctx: &Context, chooser: &mut Chooser, label: &str) -> Option<Action> {
    let (items, initial) = render(ctx, chooser, vec![]);
    assert!(initial.is_none());
    let pos = items
        .iter()
        .find(|(text, _)| text == label)
        .unwrap_or_else(|| panic!("{label} missing from {items:?}"))
        .1
        .center();
    let mut action = None;
    for pressed in [true, false] {
        let (_, next) = render(
            ctx,
            chooser,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        if let Some(next) = next {
            assert!(action.is_none());
            action = Some(next);
        }
    }
    action
}

#[test]
fn each_write_needs_a_separate_click_and_the_visual_confirmation_is_initially_clear() {
    let ctx = Context::default();
    let mut picker = header();
    assert!(matches!(
        click(&ctx, &mut picker, tr("Check lighting")),
        Some(Action::Check(7))
    ));
    let (mut owner, review) = Monitor::check(PID, 7).unwrap();
    assert!(owner.writes().is_empty());
    picker.step = Step::Checked(review);
    let Some(Action::Test(review)) = click(&ctx, &mut picker, tr("Test colors once")) else {
        panic!()
    };
    assert!(owner.writes().is_empty());
    picker.step = Step::Tested(owner.test_colors(review).unwrap(), false);
    let test = owner.writes();
    assert_eq!(
        test,
        [
            vec![192, 0, 1, 5],
            vec![196, 0, 6, 48, 0, 0, 0, 0, 48],
            vec![192, 0, 1, 1]
        ]
    );
    assert!(click(&ctx, &mut picker, tr("Play")).is_none());
    assert!(click(&ctx, &mut picker, tr(CONFIRM)).is_none());
    let Some(Action::Play(sample, timeline)) = click(&ctx, &mut picker, tr("Play")) else {
        panic!()
    };
    assert!(sample.ready() && *timeline == saved(PID));
    assert_eq!(owner.writes(), test);
    assert!(matches!(picker.step, Step::New));
    assert!(
        !render(&ctx, &mut picker, vec![])
            .0
            .iter()
            .any(|(text, _)| text == tr("Play"))
    );
}

#[test]
fn no_selector_or_approval_survives_a_changed_target_power_or_editor() {
    let timelines = [("Save".to_string(), saved(PID))].into();
    let unit = Monitor::paired(PID);
    for fault in 0..5 {
        let mut picker = header();
        let (mut owner, review) = Monitor::check(PID, 7).unwrap();
        picker.step = Step::Tested(owner.test_colors(review).unwrap(), true);
        match fault {
            0 => picker.update(Unit::paired(PID, b"twin"), 7, &timelines),
            1 => picker.update(unit, 8, &timelines),
            2 => picker.update(unit, 7, &Default::default()),
            3 => picker.forget(|u| u == unit),
            _ => {
                drop(owner);
                picker.update(unit, 7, &timelines);
            }
        }
        assert!(matches!(picker.step, Step::New | Step::Expired));
    }
    let mut catalog = State {
        headset: header(),
        ..Default::default()
    };
    catalog.timelines_changed();
    assert!(catalog.headset.selected.is_none());
    catalog.headset = header();
    catalog.disconnected(PID);
    assert!(catalog.headset.unit.is_none());
    catalog.headset = header();
    catalog.relinquish(&[unit.folder()].into());
    assert!(catalog.headset.unit.is_none());
}

#[test]
fn paired_control_is_absent_from_previews_and_other_transports() {
    let mut app = App::workspace(&Context::default());
    let mut found = vec![];
    for &pid in PRODUCTS.keys() {
        let unit = Monitor::paired(pid);
        app.hardware.inventory_current = true;
        app.hardware.arrivals = [(pid, unit)].into();
        app.hardware.connected = vec![pid];
        if app.headset_unit(pid).is_none() {
            continue;
        }
        found.push(pid);
        let product = &PRODUCTS[&pid];
        assert!(product.bluetooth && product.controls.contains(&Control::BluetoothLight));
        assert!(!scenes::candidate(pid) && !scenes::game_candidate(pid));
        app.hardware.selected = Some(pid);
        app.hardware.readings.clear();
        assert!(app.headset_level(pid).is_err());
        for (actual, draft, expected) in [(0, 0, false), (123, 120, false), (123, 123, true)] {
            app.hardware.readings = vec![(
                Control::BluetoothLight,
                Ok(Value::Brightness(actual)),
                Some(Value::Brightness(draft)),
            )];
            assert_eq!(app.headset_level(pid).is_ok(), expected);
        }
        app.hardware.reading = Some(pid);
        assert!(app.headset_level(pid).is_err());
        app.hardware.reading = None;
        app.hardware.connected.push(pid);
        assert!(app.headset_unit(pid).is_none());
        app.hardware.connected.pop();
        app.hardware.inventory_current = false;
        assert!(app.headset_unit(pid).is_none());
        app.hardware.inventory_current = true;
        app.hardware.radios.insert(pid, 0xbbb);
        assert!(app.headset_unit(pid).is_none());
        app.hardware.radios.clear();
        app.hardware.lighting_disabled = true;
        assert!(app.headset_unit(pid).is_none());
        app.hardware.lighting_disabled = false;
        app.hardware.lighting_excluded.insert(unit.folder());
        assert!(app.headset_unit(pid).is_none());
        app.hardware.lighting_excluded.clear();
        app.devices.current = Some((Unit::paired(pid, b"twin"), 1));
        assert!(app.headset_unit(pid).is_none());
        app.devices.current = None;
        app.hardware.arrivals.insert(pid, Unit::new(pid, b"USB", 1));
        assert!(app.headset_unit(pid).is_none());
        assert!(app.pending.is_none() && app.confirmation.is_none());
    }
    found.sort_unstable();
    assert_eq!(found, [0x309, 0x530, 0x534, 0x562, 0x57e, 0x57f]);
}

#[test]
fn every_confirmation_stage_fits_the_narrow_editor_in_all_languages() {
    let previous = Language::current();
    let ctx = Context::default();
    for &language in Language::ALL {
        language.activate();
        crate::ui::configure_fonts(&ctx);
        for scale in [1., 2.] {
            ctx.set_pixels_per_point(scale);
            let mut picker = header();
            let (mut owner, review) = Monitor::check(PID, 7).unwrap();
            let check = render(&ctx, &mut picker, vec![]);
            picker.step = Step::Checked(review);
            let test = render(&ctx, &mut picker, vec![]);
            let Step::Checked(review) = picker.step else {
                panic!()
            };
            picker.step = Step::Tested(owner.test_colors(review).unwrap(), false);
            let play = render(&ctx, &mut picker, vec![]);
            let mut all = std::collections::BTreeSet::new();
            for (labels, action) in [check, test, play] {
                assert!(action.is_none());
                for (label, size) in labels {
                    assert!(
                        size.width() <= 246.,
                        "{language:?} {scale} {label} {size:?}"
                    );
                    all.insert(label);
                }
            }
            for text in [
                TITLE,
                CHOOSE,
                CHECK,
                "Check lighting",
                TEST,
                "Test colors once",
                PLAY,
                CONFIRM,
                "Play",
            ] {
                assert!(all.contains(tr(text)), "{language:?} {scale} {text}");
                if language != Language::English {
                    assert_ne!(tr(text), text);
                }
            }
            assert!(all.contains("Save"));
        }
    }
    previous.activate();
}

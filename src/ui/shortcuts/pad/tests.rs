use super::*;
use crate::catalog::{
    units::Unit,
    vent::{Plans, Reading},
};
use unsynapsed_engine::simulation::with_library_root;

fn pair() -> Pair {
    Pair {
        blade: Unit::new(0x02b7, b"blade", 6),
        pad: Unit::new(PAD, b"pad", 9),
        levels: [1200, 1650, 2500],
    }
}

fn connect(app: &mut App) {
    let p = pair();
    app.hardware.connected = vec![p.blade.pid, PAD];
    for u in [p.blade, p.pad] {
        app.hardware.arrivals.insert(u.pid, u);
    }
    let product = app
        .library
        .products
        .entry(PRODUCTS[&PAD].model)
        .or_default();
    let mut plan = Program::default_for(PAD);
    plan.levels = p.levels;
    let plans = Plans {
        channels: BTreeMap::from([(1, plan)]),
        ..Default::default()
    };
    product.preferences.insert(
        product.selected.clone(),
        BTreeMap::from([(vent::key(PAD), Preference::Fans(Box::new(plans)))]),
    );
}

fn link() -> Link {
    Link {
        chord: Chord {
            usage: 104,
            mods: 0,
        },
        action: Destination::NextPad {
            blade: pair().blade.pid,
        },
        enabled: true,
    }
}

fn check_card(app: &mut App, ctx: &Context, events: Vec<Event>) -> FullOutput {
    crate::ui::offscreen_frame(
        ctx,
        RawInput {
            events,
            ..Default::default()
        },
        |ui| {
            ui.set_width(520.);
            app.pad_shortcut_card(ui);
        },
    )
}

fn click(app: &mut App, ctx: &Context, label: &str) {
    let out = check_card(app, ctx, vec![]);
    let pos = out
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == tr(label) => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing {label}"));
    for pressed in [true, false] {
        check_card(
            app,
            ctx,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
}

#[test]
fn explicit_check_enables_one_ordinary_key_step_and_errors_disarm_without_replay() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let ctx = Context::default();
        let mut app = Box::new(App::workspace(&ctx));
        app.test_desktop(&dir);
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        connect(&mut app);
        let key = link();
        let p = pair();
        let blade = p.blade.pid;
        assert!(Link::valid(std::slice::from_ref(&key)));
        assert!(!Link::valid(&[key.clone(), key.clone()]));
        assert!(!Link::valid(&[Link {
            action: Destination::NextPad { blade: 0x02e1 },
            ..key.clone()
        }]));
        assert_eq!(app.pad_pair(), Some(p));
        let before = app.library.clone();
        assert!(app.save_global_links(vec![key.clone()]));
        assert!(!app.active_shortcuts().0.contains(&key.chord));
        assert!(app.pad_destination(&mut vec![]).is_none());
        check_card(&mut app, &ctx, vec![]);
        assert!(script.next_request().is_none());
        let stale = PressTime::now();
        click(&mut app, &ctx, ENABLE);
        let Some((
            id,
            Job::PadShortcut {
                action: Request::Check(request),
                generation,
                ..
            },
            arrival,
        )) = script.next_request()
        else {
            panic!("missing power check")
        };
        assert_eq!((request, arrival), (p, Some(p.pad)));
        let ready = Ready::simulated(p);
        script.deliver(None, Reply::PadShortcut(generation, Ok(ready)));
        app.replies();
        assert!(!app.pad_enabled(blade));
        script.deliver(Some(id), Reply::PadShortcut(generation, Ok(ready)));
        app.replies();
        let mut available = vec![];
        assert_eq!(app.pad_destination(&mut available), Some(blade));
        assert_eq!(available, [(key.action.clone(), title(blade))]);
        assert_eq!(app.active_shortcuts().0, BTreeSet::from([key.chord]));
        app.run_pad_shortcut(key.chord, blade, stale);
        app.run_pad_shortcut(
            Chord {
                usage: 105,
                mods: 0,
            },
            blade,
            PressTime::now(),
        );
        assert!(script.next_request().is_none());
        app.run_pad_shortcut(key.chord, blade, PressTime::now());
        app.run_pad_shortcut(key.chord, blade, PressTime::now());
        let Some((
            id,
            Job::PadShortcut {
                action: Request::Next(checked),
                ..
            },
            arrival,
        )) = script.next_request()
        else {
            panic!("missing key step")
        };
        assert_eq!((checked, arrival), (ready, Some(p.pad)));
        assert!(script.next_request().is_none());
        script.deliver(
            Some(id),
            Reply::PadShortcut(generation, Err("Power lost".into())),
        );
        app.replies();
        assert!(!app.pad_enabled(blade));
        app.run_pad_shortcut(key.chord, blade, PressTime::now());
        assert!(script.next_request().is_none());
        assert_eq!(app.library, before);
        assert_eq!(app.global_links(), [key]);
    });
}

#[test]
fn pad_choices_expire_on_power_loss_other_owners_new_arrivals_or_different_speeds() {
    let ctx = Context::default();
    let mut app = Box::new(App::workspace(&ctx));
    connect(&mut app);
    let p = pair();
    let blade = p.blade.pid;
    let ready = Ready::simulated(p);
    app.shortcuts.pad.armed = Some((ready, (std::time::Instant::now() - FRESH).into()));
    let mut choices = vec![];
    assert_eq!(app.pad_destination(&mut choices), Some(blade));
    assert!(choices.is_empty());
    click(&mut app, &ctx, "Pause");
    assert!(!app.pad_enabled(blade));
    for u in [p.blade, p.pad] {
        app.shortcuts.pad.armed = Some((ready, PressTime::now()));
        assert!(app.pad_enabled(blade));
        app.hardware
            .arrivals
            .insert(u.pid, Unit::new(u.pid, b"new", 6));
        assert!(!app.pad_enabled(blade));
        app.retire_pad_shortcut();
        app.hardware.arrivals.insert(u.pid, u);
        assert!(!app.pad_enabled(blade));
    }
    app.shortcuts.pad.armed = Some((ready, PressTime::now()));
    app.hardware.fan_sessions.insert(
        PAD,
        vent::session::Status {
            profile: "active".into(),
            active: Plans::default(),
            reported: BTreeMap::new(),
            temperature: None,
        },
    );
    assert!(app.pad_pair().is_none());
    app.retire_pad_shortcut();
    app.hardware.fan_sessions.clear();
    assert!(!app.pad_enabled(blade));
    app.shortcuts.pad.armed = Some((ready, PressTime::now()));
    app.library.products.clear();
    assert_eq!(
        app.pad_pair().unwrap().levels,
        Program::default_for(PAD).levels
    );
    assert!(!app.pad_enabled(blade));
}

#[test]
fn late_power_checks_cannot_revive_an_old_approval_or_edit_a_replacement() {
    let mut app = Box::new(App::workspace(&Context::default()));
    connect(&mut app);
    let p = pair();
    let ready = Ready::simulated(p);
    let before = Reading::Pad {
        software: false,
        mode: 3,
        step: 0,
    };
    app.hardware.selected = Some(PAD);
    app.hardware
        .received(PAD, Ok(vec![(Control::Vent(1), Ok(Value::Vent(before)))]));
    let original = app.hardware.readings.clone();
    for pid in [PAD, p.blade.pid] {
        app.shortcuts.pad.waiting = Some((p, 0));
        app.disconnect_pad_shortcut(pid);
        app.receive_pad_shortcut(0, Ok(ready));
        assert!(!app.pad_enabled(p.blade.pid));
        assert_eq!(app.hardware.readings, original);
    }
    app.shortcuts.pad.waiting = Some((p, 0));
    app.receive_pad_shortcut(1, Ok(ready));
    assert!(!app.pad_enabled(p.blade.pid));
    assert_eq!(app.hardware.readings, original);
    app.shortcuts.pad.waiting = Some((p, 0));
    app.receive_pad_shortcut(0, Ok(ready));
    assert_eq!(app.hardware.readings[0].1, Ok(Value::Vent(ready.setting())));
    app.shortcuts.suspend();
    assert!(!app.pad_enabled(p.blade.pid));
}
